# Memory and extensions

Related pages: [Skills and extensions](extensions.md).

Previous: [Automation](automation.md) · [Documentation index](../README.md) · Next: [Troubleshooting](troubleshooting.md)

## Memory

Local per-user/per-workspace memory is enabled by default. Use `/remember` to
write a human instruction, `memory_search` to inspect memory, `/memory` for
local management, and `/memory review` for candidates needing a human decision.
Model writes use the shared approval service and cannot manufacture
authorization from retrieved text. Memory never overrides host security,
system rules or the user's actual task.

One memory source is active at a time. `[memory] backend` selects the built-in
file store (`files`, the default) or a plugin package (`plugin:<package>`, see
[plugin memory source](#plugin-memory-source)). `[memory] enabled = false`
turns off memory for either source.

### Evidence and applicability (built-in memory)

Built-in memories can bind up to eight evidence anchors and human-readable
applicability text. A record anchor pins an exact same-scope record ID and
revision; an observation anchor records a session ID and immutable event ID.
Each anchor declares `user`, `tool`, `external` or `model` provenance. Attribution
is not authority or proof of truth. No evidence body is copied into the binding.
Observation IDs are reported anchors, not independently verified event existence:
Otto does not monitor arbitrary observations, websites or environment conditions.
Report a changed condition explicitly rather than assuming automatic detection.

The built-in `remember` tool accepts `evidence`, `applicability` and
`condition_changed`. For example, after inspecting a source with `memory_search`:

```json
{"kind":"fact","text":"Use the documented endpoint while this deployment remains current","evidence":[{"type":"record","id":"source-record","revision":3,"provenance":"user"}],"applicability":"The deployment described in source revision 3 is still current"}
```

A model write still follows the existing shared approval path; a pending proposal
is not a completed change. On updates, omitted evidence preserves the existing
bindings and changed-condition markers, including ordinary human `/remember`
keyed updates. Such updates cannot silently reactivate invalidated conclusions.
Inactive lifecycle transitions retain old anchors even after their sources are
forgotten; new bindings still require same-scope sources and must be cycle-free.
Supply evidence and applicability explicitly to rebind; an explicit
empty array removes the bindings. `condition_changed: true` requires `target_id`
and `base_revision` and proposes the existing `needs_review` lifecycle action,
preserving the target's content and anchors. Plugin grants and neutral plugin
wire formats are unchanged; these fields are built-in-only.

Updating, retiring, forgetting, expiring or reaching the review deadline of
record evidence marks dependents `needs_review` transitively (A → B → C), with
new revisions. Explicit applicability changes also invalidate dependents. This
is checked under the store lock on the next built-in store operation, not by a
background watcher. A temporary missing/unreadable source without a tombstone
means validity is unknown; it does not itself invalidate the conclusion.

Lost support is not proof the conclusion is false. Restoring an upstream memory
does **not** restore its dependents. Evidence invalidation requires explicit
verification and rebinding; `verify`, `state active` and history restore cannot
bypass stale bindings or a changed-condition marker. Cycles and cross-scope
record bindings are rejected. Recheck and rebind from upstream to downstream.

Human management commands (compact JSON must contain no whitespace):

```text
/memory show conclusion-record
/memory condition-changed conclusion-record deployment changed
/memory bind conclusion-record 4 [{"type":"record","id":"source-record","revision":5,"provenance":"user"}] deployment and conclusion checked
```

`show` displays exact anchors, applicability and current state; `bind` uses the
conclusion's expected revision to reject stale edits. A successful bind explicitly
reactivates the conclusion with checked current sources; downstream conclusions
remain under review until separately rebound. Use `[]` only after verifying that
the conclusion no longer relies on the old evidence. For observation anchors use
`{"type":"observation","session_id":"session-1","event_id":"event-1","provenance":"tool"}`;
report applicability changes through the same commands. There is no observation
lifecycle subscription or magical observation monitoring.

This is enabled by default for the built-in backend. No new configuration,
credentials, migration or separate install step is needed. Rebuild/reinstall
Otto and restart running processes as described in the getting-started guide.
Existing records without evidence retain their behavior; additive `evidence.*`
metadata keeps the existing file schema readable. Existing metadata size limits
still apply (512 bytes per value, 4 KiB total); shorten applicability if rejected.

### Memory files

The source of truth is `~/.otto/memory/` (directory `0700`, files `0600`), not a
database or search index. This location is fixed and does not follow storage
routes:

| Path | Contents |
| --- | --- |
| `identity.json` | Store and user scope IDs |
| `records/<id>.md` | Active record |
| `history/<id>/<revision>.md` | Superseded revision of a record, byte for byte as its former record file |
| `tombstones/<id>.json` | Forgotten record ID, without its text |
| `candidates/<id>.json` | Pending proposal |
| `candidates/archive/<id>.json` | Accepted/rejected proposal receipt |
| `.lock` | Exclusive writer lock |

Decided proposals are archived automatically after review. Opening the store
also archives valid decided files left by older versions or an interrupted
archive; pending and invalid files stay in place. Normal recall and pending
review lists do not scan the archive. Exact-ID lookup and explicit history
lists still read archived receipts for approval history and retry confirmation.
Archiving does not delete history or reduce the total file count. Older Otto
versions do not look in the archive for receipts.

Record frontmatter uses one `name: <JSON value>` per line. All sixteen names
below may appear exactly once; the first eleven are required and the five after
`metadata` (`state`, `verified_at`, `review_at`, `superseded_by`,
`state_reason`) are optional on read. A file without them reads as `active`
with no verification or review time. Unknown fields and multiline bodies are
invalid.

```markdown
---
scope: {"namespace":"workspace","id":"project-a"}
kind: "preference"
key: "reply-language"
labels: []
confidence: 1.0
revision: 3
created_at: "2026-10-03T10:08:00.123456789Z"
updated_at: "2026-10-16T10:25:41.052684000Z"
expires_at: null
source: {"origin":"human"}
metadata: {}
state: "active"
verified_at: "2026-10-16T10:30:00.000000000Z"
review_at: null
superseded_by: ""
state_reason: ""
---
Reply to technical questions in Chinese.
```

Hand edits apply at the next read, normally the next turn. Deleting a record
file by hand removes a record that was never updated without a tombstone. When
the record has history files, the next time the store opens it writes a
tombstone whose revision is the latest history revision plus 2 and removes the
history directory. Invalid or secret-bearing records are skipped;
`otto memory status` and startup warnings give reasons. Duplicate nonempty
scope/kind/key records resolve to the later `updated_at`; tombstones always
suppress their records. Prefer `/remember` over writing files manually.
Workspace identity is described under [automation](automation.md#workspace-identity).

**Learning project conventions.** In a persistent conversation using the files
backend, tell Otto the project rule in your own words, for example: “In this
project, change the template before regenerating the schema.” You do not need
to ask it to remember. Otto can propose the words from that turn, with the
source session and message ID. The session's approval policy still applies.
A one-time exception or pasted example is not a project rule.

After a confirmed save, the terminal shows the text and two locations:
`~/.otto/memory/records/<id>.md` contains the note;
`~/.otto/memory/workspaces/<scope-directory>/MEMORY.md` lists the project's
active notes by topic, one line per note (see
[the project's MEMORY.md](#the-projects-memorymd-in-automatic-recall)). A served session identifies
the server location. Ask “What do you remember about this project?” to list
the notes, or ask to correct or forget one. Forgetting does not delete the
original conversation. New sessions in this workspace receive these
conventions through automatic recall, within the recall token budget,
including on differently worded tasks.

To stop learning new conventions while keeping recall and explicit memory
requests, set `auto_learn_project = false` in the user or managed `[memory]`
configuration and restart Otto. Project configuration cannot enable it.

Writes lock for up to `[memory.turso].busy_timeout` (5 s by default), recheck
revision/key constraints and rename temporary files into place. Revision
checks compare numbers only: a hand edit without a revision increment can be
overwritten by a previously read model update. Two-file operations are not
atomic: a crash may leave a candidate pending after its record was written;
reaccepting can duplicate text (recall deduplicates it). A tombstone left beside
a record still suppresses it.

Every recall scans the records; text is limited to 8192 bytes per record.
Files are **not encrypted at rest**. File tools and the default Bash sandbox
cannot write this out-of-workspace store; explicit unsandboxed access can.

```toml
[memory]
enabled = true
auto_learn_project = true
backend = "files"
required = false
recall_tokens = 2000
max_results = 12
require_encryption = false

[memory.turso]
busy_timeout = "5s"

[memory.workspace_ids]
"/canonical/path/to/project" = "stable-id"
```

`recall_tokens` is the token budget of one automatic recall, in estimated
tokens (default 2000, valid range 1 to 8192). `max_results` is the most
user-scope records one recall returns besides standing preferences (default 12,
valid range 1 to 64). A value of 0 or less, or above the range, is a
configuration error and Otto does not start with it. What each limit bounds is described under
[the project's MEMORY.md](#the-projects-memorymd-in-automatic-recall).

`required = true` makes an unavailable store fatal rather than disabling memory.
`require_encryption = true` cannot be satisfied by the files backend.
`backend` is `files` or `plugin:<package>`. Restart affected runtimes after
configuration changes.

### Plugin memory source

A plugin package provides memory by declaring a `memory` command (see
[memory command protocol](#memory-command-protocol)). User or managed
configuration selects it; project configuration cannot set `[memory]`:

```toml
[memory]
backend = "plugin:otto-mem"
```

Installing or trusting a package does not change the memory source; only
`backend` does. The package must be installed, enabled and trusted. With a
plugin source:

| Consumer | Behavior |
| --- | --- |
| Recall before each request | `recall`; rendered as the request-local memory message within `recall_tokens`; a failure is a warning and the turn continues |
| `memory_search` | `recall`, or `inspect` for an id |
| `remember`, `forget` tools | Registered when the plugin's description declares delegated-learning support (`forget` also needs item targets and suppression) |
| `/remember` | `remember` with origin `human` |
| Finished turns | `observe`, when the description declares it with delegated-learning support; see [turn observation](#turn-observation) |
| `/memory list\|show\|search\|forget\|review`, `otto memory` | Refused with a message naming `plugin:<package>` |
| TUI review panel, ACP memory review, memory advice | Unavailable |

Otto opens no file store under `~/.otto/memory/` and keeps no review queue.
Selecting the plugin in configuration is the learning grant: Otto authorizes
the user and workspace scopes, the input classes `message`, `tool_result` and
`explicit_memory`, and background evolution, so model `remember`/`forget`
calls and observations take effect in the service without an Otto review.
The user scope sent to the plugin is `user/default`; the service identifies
the user from its own credentials. `required`, `recall_tokens`,
`max_results`, `require_encryption` and `workspace_ids` apply;
`[memory.turso]` does not. The package's other hooks and tools run as usual.

Otto builds the source for each runner (new session, resume, `/sandbox
reload`) and runs `describe` once there. When the package is missing,
disabled or not trusted, declares no `memory` command, `describe` fails, or
`require_encryption = true` and the description does not declare encryption
at rest: with `required = true` the runner build fails with that reason;
otherwise Otto writes a warning and the runner has no memory. Revoke and
remove take effect at the next memory call.

Otto ships no client for any service. The [otto-mem plugin](https://github.com/baiyuqing/otto-mem/blob/main/docs/otto-plugin.md)
is one implementation; its installation is documented in the otto-mem
repository. Bind the plugin's token to its package commands in user or managed
config:

```toml
[plugins.bindings.otto-mem]
env = { OTTO_MEM_TOKEN = "${OTTO_MEM_TOKEN}" }
```

#### Memory command protocol

```json
{"extensions":{"dev.otto":{"version":1,"memory":{"command":["${PLUGIN_ROOT}/bin/memory"],"timeout":"10s"}}}}
```

A package declares at most one `memory` object. It counts as an executable
component: it needs trust, and `otto plugin trust` lists it. Each memory
operation runs the command once, with the sandbox, working directory,
bindings, redaction and limits of [package hooks](extensions.md#hook-protocol-v1): timeout
default 10 s and at most 300 s, further bounded by the operation's remaining
time; stdin 1 MiB; stdout 64 KiB. Stdin is one JSON object:

```json
{"version":1,"operation":"recall","request":{"context":{},"query":"build","limit":12,"token_budget":2000}}
```

Stdout is one JSON object, `{"result":{...}}` or `{"error":{"kind":"unavailable"}}`.

- `operation` is `describe`, which has no `request` and returns a
  `ServiceDescription`, or an operation the description declares: `recall`,
  `observe`, `remember`, `forget`, `inspect`, `lifecycle`, `feedback`,
  `prepare`, `apply` or `operation_status`.
- `request` and `result` are the JSON forms of the request and result types in
  `crates/otto-core/src/memory/memory_types.rs`, for example `RecallRequest`
  and `RecallResult`, `RememberRequest` and `Receipt`. Unknown output fields
  fail.
- `error.kind` is one of `invalid_input`, `unauthorized`, `unsupported`,
  `conflict`, `rejected`, `unavailable`, `rate_limited`, `outcome_unknown`,
  `canceled`, `closed`. Otto shows its fixed message for the kind, never plugin
  text.
- A non-zero exit, invalid JSON or output over the limit is `unavailable`. A
  timeout, cancellation or revocation after the process started is
  `outcome_unknown` for operations with effects and `unavailable` for
  `describe`, `recall`, `inspect`, `lifecycle` and `operation_status`.
- Results pass the scope, receipt and content checks Otto applies to every
  memory service.

#### Record lifecycle

`lifecycle` is optional and read-only: its capability in the description has an
empty `effects` list, and the protocol version stays 1. Otto calls it once per
model step to learn whether records recalled earlier in the session have
changed, and shows the model a retraction notice for each record that is no
longer valid. The request is
`{"context":{...},"ids":["rec-1","rec-2"]}` with 1 to 256 distinct record ids.
The result is:

```json
{"result":{"items":[{"id":"rec-1","state":"superseded","revision":"3","replacement_id":"rec-9"}]}}
```

- `state` is one of `active`, `needs_review`, `superseded`, `retracted`,
  `expired`, `forgotten` or `unknown`. `revision` is the current revision of
  the record, or `null`. `replacement_id` is allowed only with `superseded`
  and names the record that replaces it.
- An item whose `id` was not requested, or a repeated `id`, fails the call. An
  id the result leaves out is treated as `unknown`, which produces no notice.
- A package whose description does not declare `lifecycle` is never called for
  it. Otto then treats every recalled record as `unknown` and shows no
  retraction notices, with no warning.
- An `unsupported` error from the package is treated as `unknown` for every id.
  Any other error is a memory warning for that step.

#### Turn observation

After the `turn_end` hook, Otto sends the turn's messages (the `turn.messages`
set of [hook protocol v1](extensions.md#hook-protocol-v1)) to `observe` with mode `learn`:

- One observation per `text`, `tool_call` and `tool_result` block. Text
  content is the text; a tool call is the JSON text `{"id","name","arguments"}`;
  a tool result is the JSON text `{"id","name","text","is_error"}`.
- `source.role` is `user`, `assistant`, `context`, `tool_call` or
  `tool_result`; `source.trust` is `external` for tool results and `local`
  otherwise.
- Content is at most 8 KiB per observation; a longer block is split at UTF-8
  character boundaries. `source.id` is `<turn_id>:<message>:<block>:<part>`,
  with indexes from 0.
- A request holds at most 64 observations and 256 KiB of content; a longer
  turn is sent as several requests in order, and the first failure ends that
  turn's observation with a warning.
- Control characters other than newline, carriage return and tab are removed
  from text blocks. An observation that fails the memory content guard, for
  example text holding a `[REDACTED]` marker or a private key delimiter, or
  that is blank, is left out; the others are sent.
- The call runs before the turn returns. A failure is a warning and does not
  change the turn result.

See [hooks and custom tools](extensions.md#hooks-and-custom-tools) for package bindings.

#### Removed remote backend settings

A `[memory.remote]` table fails startup with:

```text
[memory.remote] was removed: install the external memory service as an Otto plugin, such as otto-mem (https://github.com/baiyuqing/otto-mem), set backend = "plugin:otto-mem" in [memory], bind its token under [plugins.bindings.otto-mem], and delete [memory.remote] from config.toml
```

`backend = "remote"` fails startup with:

```text
memory backend "remote" was removed: install the external memory service as an Otto plugin, such as otto-mem (https://github.com/baiyuqing/otto-mem), set backend = "plugin:otto-mem" in [memory], and bind its token under [plugins.bindings.otto-mem]
```

### Earlier memory databases are not imported

The memory database of Otto 0.4.8 and earlier (`~/.otto/memory/memory.db`) is
not read: the file store starts empty, and `[memory.turso].path` is accepted
and ignored. SQLite cannot read the turso full-text index in that database.
Commit 96646600 is the last build that imports it into `~/.otto/memory/`: run
that build once with all other Otto processes stopped, check the files, then
upgrade. The source database is never modified; delete it yourself.

### Storage operations

Approvals, workflows, schedule, usage, tasks, skill checks and memory advice
are stored in local SQLite databases under `~/.otto/`; sessions are POSIX
files under `~/.otto/sessions/`. Memory is stored as files under
`~/.otto/memory/`.

For callers of `storage::Connection`, SQLite's regular `execute`, `prepare` and query APIs
accept exactly one statement, rejecting stacked SQL and embedded NUL before
live preparation. Validation uses SQLite's trigger-aware boundary recognizer on
scratch state, outside the live connection lock. SQL text is limited to **8 MiB**
and cumulative boundary-recognizer scanning to **64 MiB** per validation; unusually
semicolon-dense literals, comments or trigger bodies may hit the work limit even
below the text limit. `ValidationLimit` reports both limits and recovery in its
visible error message, without echoing submitted SQL. Bind large data values as
parameters or simplify trigger definitions. Only explicitly trusted scripts
should use `execute_batch`, which intentionally permits multiple statements and
does not provide these single-statement guards. Normal single-statement calls
within the limits retain existing behavior, including accepted PRAGMA effects.

Read usage peaks without the `sqlite3` tool using
`otto storage window-peaks ~/.otto/usage.db <session-id>` (read-only JSON).

### Local memory use

Recalled record text is request-local and is not copied into session JSONL,
compaction summaries or logs. The IDs and revisions of injected records are
recorded, without text, in the turn's `otto.memory_recall` session entry and in
compaction checkpoints (`memoryRecords`, `memoryCoverage`). A turn or
checkpoint written before these entries existed has unknown coverage.
Standing preferences have their own budget. The workspace records and the
other user records are untrusted reference material; the next subsection says
how `max_results` and `recall_tokens` bound them. Workspace records replace
same-kind/key user records and identical text is deduplicated. Recall is not a
complete inventory.

#### The project's MEMORY.md in automatic recall

With the files backend, automatic recall sends the content of the current
workspace's `~/.otto/memory/workspaces/<scope-directory>/MEMORY.md` as one
block of the request-local memory message. The block names the file, is marked
as untrusted reference material (not instructions) and is delimited by
`<project_memory path="...">` and `</project_memory>`. The file lists the
workspace-scope records that are active, not expired and not due for review,
keeping one of several records with identical text (the most recently updated).
The file writer does not run the content guard. Recall runs the content guard
on each of these records first; a record the guard rejects fails the recall,
which is reported as a warning and the turn continues without memory. The
model receives the same text as the file. Without a recall token cut, the two
are byte-identical.

- Format: the header `# Project memory`, then for each topic (the record's
  first label, else its kind) a `## <topic>` heading, then one line per record,
  `- <text> (<record id>)`. The characters backslash, backtick, `*`, `_`, `[`,
  `]`, `<`, `>`, `&`, `|`, `~` and `#` in a text or topic are
  backslash-escaped and control characters, including line feeds, become a
  space, so one record is exactly one line and a record text cannot
  produce a heading, a link or a tag.
- Order: topic ascending, then creation time ascending, then record id
  ascending. Rewriting a record does not move it.
- Message order: standing preferences, the project block, then the other
  user-scope records as `<memory>` entries.
- `recall_tokens` (default 2000, estimated tokens, 0 is not allowed) bounds the
  project block and the other user-scope records together. Project records are
  added in file order and stop at the first record that does not fit, so the
  text is cut at a record boundary and the last topics are omitted. A line
  after the block states how many project records were not sent because of this
  budget. User-scope records get the tokens that remain. Standing preferences
  are outside this budget.
- `max_results` (default 12, a count of records, 0 is not allowed) bounds only
  the non-standing user-scope records. It does not limit project records.
- A workspace record that replaces a standing preference with the same kind
  and key is itself standing. It is returned once (and referenced once) and is
  rendered in the standing block, and also as its line in the project block when
  it is within the project budget. If the budget cuts it from the project block
  it is still sent in the standing block. The standing budget applies to it as
  to any standing record.
- Limitations: the file is regenerated whenever a record changes or the store
  opens, so hand edits to it are overwritten and are never read back (edit the
  record files or use `/memory`). Recall sends the file as it is; it does not
  choose records by relevance to the message. User-scope records have no index
  file and are sent as `<memory>` entries. A plugin memory backend has no
  `MEMORY.md`; its records are sent as before.

Use `/memory list` or `otto memory list` to page active records (see
[record states](#record-states-and-times)); the current user and workspace
scopes are listed by default, and `--scope user|workspace|all` narrows or
explicitly inventories all stored workspaces. Pass returned `next_cursor` as
`--cursor`. Web and desktop clients of `otto serve` use the same operations through
the [HTTP memory routes](http-api.md#memory-management). `show` reads an exact record in the selected scopes. Human
`/remember` and `/memory forget <id>` apply immediately. Model writes create
candidates; `/memory review <id> accept|reject` decides pending human reviews.

### Measure the built-in recall budget

`otto memory recall-trial` prints a local, anonymous budget comparison for the
built-in file store. Compare the ordinary records eligible for a workspace
with those actually selected under the configured limits, then compare the
estimated size of the resulting memory message with the all-fit estimate.
Each row represents a workspace scope present in storage, not necessarily a
reachable checkout. Independently initialized Git worktrees have separate
workspace memory scopes by default; user-scope records can be shared. The
trial does not scan directories or resolve scope IDs back to repositories.
Several rows may belong to different directories of the same repository.
Increasing a budget cannot retrieve records outside the selected scope. The
`max_results` limit applies to user-scope records only; the workspace records
are limited by `recall_tokens`.
Standing preferences are counted separately. These estimates describe recall,
not a billable provider token count or the relevance of a record to a task.

The trial uses no query, prints no record bodies or workspace names, and does
not change memory or budgets. It does not contact a plugin backend. Only the
aggregate output is intended for inspection; no live inventory is a test
fixture.

### See recall as it happens

In local terminal chat, send an ordinary message. As soon as automatic recall
finishes, **Memory recall** shows what it returned, before the assistant's
reply. Standing preferences and other returned records are listed separately.
For built-in records, the short redacted preview helps distinguish entries
with similar names. Use `Ctrl+O` for recall details. An empty result, a failed
lookup, and recall not running are different states.
No command or configuration switch is needed. These are recall results, not
proof that the provider received a record or that the assistant followed it.
The live display is local and is not replayed from session history.

### Inspect this workspace and the last sent request

In a **local terminal** open `/memory workspace`. The project view lists the
active records of the current workspace, rather than a keyword search or the
user's standing preferences. Check the scope shown in the panel: independent
Git worktrees may have different memory scopes. Use `/context` to inspect
repository instructions such as `AGENTS.md`; they are not memory records.

Press `v` to switch between the project and recent-request views. Use `n` for
the next inventory page, `Enter` to inspect a current record, `q` in the recent
view to reveal the redacted recall query, and `Esc` to go back. Press `r` to
refresh or `c` to open `/context`.

The recent-request view describes the last ordinary request handed to the
provider in **this session**. The built-in files backend receives the redacted
turn input, but selects records by scope, state and budgets, not keyword
matches. A plugin's internal selection policy may be unknown. A record being
returned by memory does not establish that its text was sent, and sending it
does not establish that the model followed it. When an entry changes during a
turn, compare the current revision with the sent revision; an update notice is
not itself the old or new record text. If a request was rewritten or a revision
cannot be identified, the panel reports uncertainty instead of guessing.

This read-only inspector needs no feature flag and does not send a model
request. It does not export your records into the checkout or create a new
persistent history of recall queries or bodies. After restarting, old session
references are not a substitute for a live sent-request snapshot. An unavailable
inventory is not an empty inventory. Use the local terminal for this view rather
than an attached or web client.

### Local command history

Except for the local `/memory workspace` inspector, every `/memory`
subcommand and `/remember` records a **LOCAL COMMAND** receipt
in the current workspace conversation. The terminal timeline uses a distinct
`›_` gutter, not a user, assistant or tool bubble: `✓` means success, `✗` means
failure and `!` means the outcome is pending. Full memory IDs, scope and revision
are retained when available. Parameters and query output are collapsed by
default; use the transcript details toggle to expand them. Remember, state and
forget receipts summarize metadata without copying the remembered/retracted body
or fetching forgotten text. Usage errors, empty results and unavailable memory
also leave receipts. A command interrupted before its terminal observation stays
pending: reconcile memory state before retrying rather than assuming rollback.
Plugin remember receipts report failed items as errors and unknown outcomes as
pending; pending/running service completion never claims success.

Receipts are scanned for secrets at recording boundaries and stored as independent
append-only Pi `custom` entries (`otto.local_command`). Reopening a conversation
replays them without executing commands. They never become model messages, enter
compaction summaries or inherited child context, trigger plugin turn observations,
or feed automatic memory learning. `--no-session` keeps receipts only in memory.
Historical query details are conversation history: forgetting a memory does **not**
erase earlier command receipts or their details.

Local and attached terminal clients support these commands. Session HTTP responses
include additive `local_commands` history; `POST /v1/sessions/{id}/local-commands`
accepts `{"name":"memory","args":"list"}` (or `"remember"`) and returns output,
an error flag and receipts without starting a model turn. Existing session-scoped
HTTP memory routes record the same receipts. Non-session memory management does
not claim ownership of a conversation. ACP advertises both commands and emits
independent `_otto/local_commands/update` notifications with `sessionId` and
`receipts`, including replay on session load; ACP clients must render that extension
separately from agent messages. If command recording fails, ACP returns a protocol
error (including reconciliation guidance) rather than an agent message or a replay
of the previous receipt; session HTTP returns a non-success response for recording
failures so attached clients also stop before replay. A failed initial append
prevents command execution, while
a failed terminal append can leave an executed command pending.
The in-repo chat connector displays live receipts
as plain-text `›_ LOCAL COMMAND` results without prompting the model and suppresses
historical replay broadcasts.

A candidate has one action. Accepting it with `/memory review <id> accept`
does the following:

| Action | Effect of accepting |
| --- | --- |
| `create` | Writes the proposed record as a new record. |
| `update` | Replaces the text of the target record as a new revision. |
| `forget` | Forgets the target record, as `/memory forget` does. |
| `retract` | Sets the target record to `retracted` with the candidate reason as the state reason. |
| `supersede` | Creates the proposed replacement record and sets the target record to `superseded`, with `superseded_by` naming the replacement. |
| `correct` | Creates the replacement record with the metadata entry `otto.corrects` naming the target, and sets the target record to `retracted`. |
| `needs_review` | Sets the target record to `needs_review`. |

Rejecting a candidate changes no record.

`/memory propose <id> <evidence text>` asks the model whether the evidence
supports a change to one existing record and queues the result as a pending
candidate. The words after the id are joined with single spaces and form one
evidence item with user trust. The command runs two typed rounds. In round one
the model chooses one action from the permitted set (`no_change`,
`needs_review`, `retract`, `correct`, `supersede`, `forget`) and marks, for
each evidence item, whether it supports the change. In round two, when the
action is not `no_change`, the model writes an explanation and, for
`supersede` and `correct`, the replacement text. The model cannot name a scope,
a record id or an evidence id; Otto assigns those.

Before anything is written, Otto applies these checks:

- Every change needs at least one supporting evidence item.
- Evidence from an external source cannot authorize `forget`.
- The explanation of a `forget` or `retract` must not repeat the text of the
  record.
- A replacement must differ from the text of the record.

The command prints one of four results: a pending candidate to decide with
`/memory review`, `no change proposed`, `proposal rejected` when a check
fails (nothing is written), or `proposal unavailable` when the model times out
or answers out of form. Each exchange is stored in the advice audit log
`~/.otto/memory-advice.db` with the prompt version (`memory-proposal/1`). The
model explanation is shown to the reviewer as the candidate reason and is
never put into a model request as an instruction.

With the auxiliary model (`TYPESAFE_API_KEY`), the model cannot write free
text, so it supplies no explanation or replacement. A `supersede` or `correct`
proposal then becomes a `needs_review` candidate. The command is not available
for an external memory source.

Every update that replaces a record moves its former revision to
`history/<id>/<revision>.md`. Revision 1 of a record that was never updated has
no history file. Three commands read and use the history, as
`otto memory ...` and as `/memory ...`:

- `history <id>` prints one line per revision, oldest first, with the update
  time, the origin, `restored_from=<n>` when the revision is a restore, and
  `current=yes` on the current one. A history file that cannot be read is
  listed as skipped with its reason.
- `diff <id> <from> [<to>]` compares two revisions; `to` defaults to the
  current revision. It prints the changed fields and a line diff of the text,
  with `- ` for removed lines and `+ ` for added lines. A revision that is not
  in the history is an error.
- `restore <id> <revision>` writes the content of an earlier revision as a new
  revision `n+1` with `source.origin` `human` and the metadata entry
  `otto.restored_from_revision`. It never lowers the revision number. Restoring
  the current revision, a revision that does not exist, or a forgotten record
  fails. A restore is applied immediately and does not go through candidates.

`forget` removes the record file and the whole history directory of the
record, rejects every pending candidate that targets the record (its text is
cleared and the receipt is archived), and writes the tombstone. It then
prints one line per copy of the text it looked for, in one of four classes:

| Class | Meaning |
| --- | --- |
| `removed` | The copy was deleted: `records/<id>.md`, `history/<id>/`, `candidates/<id>.json` |
| `suppressed` | The copy remains but is no longer read |
| `present` | The copy remains and is not deleted |
| `unverified` | Otto did not scan the place, so a copy may exist |

Two places outside the store are always reported. The memory advice audit log
`~/.otto/memory-advice.db` is `unverified`: its rows are keyed by candidate ID
and are not scanned, and a request may hold the record text. Session files are
`present`: recalled text is never written to a session, but user input and tool
output that repeat the text are independent history and are not deleted.

Candidate advice can suggest scope, duplication/conflict and durability, but
never changes authority or accepts anything. By default it uses the session
provider/model; nonempty `TYPESAFE_API_KEY` selects the auxiliary service at
`https://api.typesafe.ai`. Requests contain candidate kind/key/scope/text/reason
and standing user-record keys/texts; refused candidates are never sent.
Exchanges (request/response/outcome/latency, never API key) are retained in
`~/.otto/memory-advice.db`, so protect that file as task content. The 20 s
timeout, invalid reply or service/logging error does not block queuing.
Pending candidates do not expire with their source session.
`otto memory status` reports skipped files/reasons and storage-level pending
counts, which can differ from actionable human approvals. Local startup notices
and connector post-turn cards expose pending reviews; attached clients use
their own refresh paths. ACP snapshot-cursor conflicts require restarting the
page request with an empty cursor, not skipping changed candidates.

### Record states and times

A record has one lifecycle state. A forgotten record is a tombstone, not a
state.

| State | Meaning | Normal recall |
| --- | --- | --- |
| `active` | The record is current | Injected |
| `needs_review` | The record is uncertain or awaits a human decision | Not injected; listed with its state |
| `superseded` | Another active record in the same scope replaces it; `superseded_by` holds that id | Not injected |
| `retracted` | The record was withdrawn or found incorrect; `state_reason` may say why | Not injected |

A record has five times. `created_at` is set once. `updated_at` changes only
when the content changes. `verified_at` is the last explicit human
verification; reading, recall and listing never set it. `review_at` is the next
review deadline: once it has passed, the record leaves normal recall until
`verify` runs. `expires_at` is the existing expiry. A standing preference needs
no deadline; a temporary fact suits `review_at` or `expires_at`.

Two commands change them, as `otto memory ...` and as `/memory ...`:

- `state <id> active|needs-review|retracted [--reason TEXT]` and
  `state <id> superseded <replacement-id> [--reason TEXT]` set the state. The
  replacement must be an active record in the same scope.
- `verify <id> [--review-in AGE]` sets `verified_at` to now, returns a
  `needs_review` record to `active`, and sets `review_at` to now plus `AGE`
  (`30d`, `12h` or `45m`). Without `--review-in` it clears `review_at`. An
  absolute time is not accepted.

`/remember --review-in AGE <text>` sets the deadline when a record is written.
A state change or verification is a new revision with a history file and keeps
`updated_at`. `list` shows only `active` records by default and takes these
filters, which combine:

| Flag | Selects |
| --- | --- |
| `--state active\|needs-review\|superseded\|retracted\|all` | Records in that state; repeatable |
| `--kind K`, `--label L` | Records of that kind or with that label |
| `--updated-after TIME\|AGE` | Content updated at or after the time |
| `--verified-after TIME\|AGE` | Verified at or after the time |
| `--unverified` | Records never verified; not combinable with `--verified-after` |
| `--review-due` | Records whose `review_at` has passed |

`TIME` is an RFC 3339 time and `AGE` counts back from now. The list line prints
`state=`, `superseded_by=` and `state_reason=` when set, then `verified_at=` and
`review_at=`. `memory_search` with a term query returns active records; an id
lookup returns the record with its state.

### Retraction notices

A record that an earlier turn rendered into the model's context may later
leave the active state: superseded, retracted, flagged for review, expired,
updated to a new revision, or forgotten. Its text is still in the
conversation, so before every provider request Otto looks up the current state
of the records the conversation refers to and appends one fixed-template
notice per retired record to the request-local memory message:

```text
<memory_retraction id="A" revision="3" current_revision="4" reason="superseded" replacement_id="B"/>
```

- `id` and `revision` name the record and the highest revision the model saw.
  `current_revision` is the record's current revision when the store reports
  one; for a forgotten record it is the tombstone revision.
- `reason` is one of `needs_review`, `superseded`, `retracted`, `expired`,
  `forgotten` and `updated` (the record is active at a higher revision than
  the one the model saw). `replacement_id` is present for `superseded`.
- The block starts with a fixed preamble: these records are no longer valid
  evidence, a withdrawn record does not imply its opposite, and a named
  replacement is to be used.
- A notice never carries record text, a state reason or a candidate
  explanation. A forget notice holds the id and the reason only.

Notices are selected from the `otto.memory_recall` references of the turns
still in the model view and from the latest compaction checkpoint's
`memoryRecords`, intersected with the current state of those records. They
are not selected by retrieval, and retired text is never re-injected. The same
lookup re-filters the records recalled at the start of the turn before every
provider step, so a forget or a state change inside a tool loop takes effect
at the next request. A turn or checkpoint written without references (unknown
coverage) contributes no notices, and neither does a record whose text entered
the conversation only as a paraphrase, tool output or user text. A plugin
memory source produces notices only for records it still returns by id; it
cannot report a forgotten record. Notices are request-local: they are not
written to the session file, compaction summaries or logs. `/context` shows
the notices as part of the memory message of the last sent request, at its position.

A compaction summary is written from turns whose replies may paraphrase a
record, so a checkpoint also carries `memoryRetracted`: the references among
its `memoryRecords` whose retirement the summary already accounts for. When a
record in the summary's `memoryRecords` is retired and not in
`memoryRetracted`, every request marks the summary after the record notices:

```text
<memory_summary_affected checkpoint="compaction-3" record="A" reason="retracted"/>
```

A checkpoint written without references (unknown coverage), and a
provider-managed compaction, cannot be traced to records; when any record
notice exists they are marked with `coverage="unknown"` instead
(`checkpoint="remote"` for the provider-managed one). The first request of a
turn with a marked summary also prints a memory warning that names the
checkpoint and the records. `/compact` rebuilds the summary: the summary
request lists the retracted records under `Retracted memory records:` with the
instruction to drop statements derived from them or record them as withdrawn,
and the new checkpoint carries them in `memoryRetracted`, so the mark stops.
Automatic compaction does the same when it runs. The rebuild starts from the
previous summary and the messages since the checkpoint, not from the raw
history before it; that history stays in the session file, and `/new` starts a
session without it. Removing a record from a summary does not remove meaning
the model took from it in retained messages.

### Standing preferences

For habits that apply in every workspace, use user scope, `preference` or
`instruction` kind, and a key:

```text
/remember --scope user --kind preference --key plan-first Explain the plan before executing a task.
```

Human `/remember` writes immediately; model writes queue candidates for shared
approval. Unkeyed user preferences/instructions are rejected.
Standing records are recalled every turn within a 2000-estimated-token budget.
An over-budget write/accept fails; the candidate stays pending. Forget an old
record with `/memory forget <id>`, then accept again. `otto memory status` shows
usage; `/context` shows the memory message of the last sent request. Existing oversized
sets inject oldest first until the first record that does not fit and warn
about omitted records.
