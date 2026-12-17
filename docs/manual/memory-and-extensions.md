# Memory and extensions

Related pages: [Skills and extensions](extensions.md).

Previous: [Automation](automation.md) · [Documentation index](../README.md) · Next: [Skills and extensions](extensions.md)

## Memory

Otto has no built-in memory store. Memory records come only from a plugin
memory source, which is a [plugin package](extensions.md#plugin-packages) that
declares a `memory` command. With no source configured there is no memory:
Otto does not recall, observe or store anything, does not register the
`memory_search`, `remember` and `forget` tools, and `/remember` fails with
`memory is not available`. Memory never overrides host security, system rules
or the user's actual task. Recalled records are reference material, not
instructions.

What the plugin remembers, how it stores it, which records it returns and how
it forgets them are the plugin's behavior. Otto sends requests, bounds the
amount of recalled text, renders it into the request, and shows the model
a notice when a record it saw earlier is no longer valid.

### Configuration

User or managed configuration selects the source. Project configuration
cannot set `[memory]`. Keys that `[memory]` does not define fail configuration
parsing.

```toml
[memory]
enabled = true
backend = "plugin:otto-mem"
required = false
recall_tokens = 2000
max_results = 12
require_encryption = false

[memory.workspace_ids]
"/canonical/path/to/project" = "stable-id"
```

| Key | Meaning |
| --- | --- |
| `enabled` | Default `true`. `false` turns memory off for any source. |
| `backend` | Empty (default) means no memory. `plugin:<package>` selects a plugin package. Any other value is a configuration error. |
| `required` | Default `false`. `true` makes a source that cannot start fatal for the runner instead of disabling memory with a warning. |
| `require_encryption` | Default `false`. `true` requires the plugin's description to declare encryption at rest. |
| `recall_tokens` | Token budget of one automatic recall, in estimated tokens. Default 2000, valid range 1 to 8192. |
| `max_results` | Most records one automatic recall requests. Default 12, valid range 1 to 64. |
| `workspace_ids` | Overrides the workspace scope id for a canonical workspace path, see [workspace identity](automation.md#workspace-identity). |

A `recall_tokens` or `max_results` value of 0 or less, or above its range, is
a configuration error and Otto does not start with it. Restart affected
runtimes after configuration changes.

### Plugin memory source

A plugin package provides memory by declaring a `memory` command (see
[memory command protocol](#memory-command-protocol)). Select it with:

```toml
[memory]
backend = "plugin:otto-mem"
```

Installing or trusting a package does not change the memory source. Only
`backend` does. The package must be installed, enabled and trusted. The
consumers of a plugin source are:

| Consumer | Behavior |
| --- | --- |
| Recall before each request | `recall`, rendered as the request-local memory message within `recall_tokens`. A failure is a warning and the turn continues. |
| Record lifecycle before each model step | `lifecycle`, when the description declares it. Drives [retraction notices](#retraction-notices) and compaction summary marks. |
| `memory_search` | `recall`, or `inspect` for an id. |
| `remember`, `forget` tools | Registered when the plugin's description declares delegated-learning support (`forget` also needs item targets and suppression). |
| `/remember` | `remember` with origin `human`. |
| Finished turns | `observe`, when the description declares it with delegated-learning support. See [turn observation](#turn-observation). |

Otto keeps no review queue for memory changes. Selecting the plugin in
configuration is the learning grant: Otto authorizes the user and workspace
scopes, the input classes `message`, `tool_result` and `explicit_memory`, and
background evolution, so model `remember` and `forget` calls and observations
take effect in the service without an Otto review. The user scope sent to the
plugin is `user/default`, and the service identifies the user from its own
credentials. The package's other hooks and tools run as usual.

Before sending memory to the service, Otto rejects explicit writes with
recognizable credentials in the text or metadata. Examples include English
and Chinese password and API key assignments, private key delimiters and
common token formats. Detection is heuristic: unlabeled or encoded values can
escape detection. Do not submit secrets. This does not purge existing records.

Otto builds the source for each runner (new session, resume, `/sandbox
reload`) and runs `describe` once there. When the package is missing,
disabled or not trusted, declares no `memory` command, `describe` fails, or
`require_encryption = true` and the description does not declare encryption
at rest: with `required = true` the runner build fails with that reason.
Otherwise Otto writes a warning and the runner has no memory. Revoke and
remove take effect at the next memory call.

The sandbox applies to the `memory` command like any other plugin command,
with one addition. Only the `memory` command of the package selected by
`backend` may write `~/.otto/memory` and its subpaths, besides the workspace
and the session's private temporary and cache directories. The path is fixed
and cannot be changed by configuration, a plugin manifest or model arguments.
The grant is not given to the same package's hooks and tools, to other
packages, to standalone hooks or to the Bash tool. When Otto builds the
source it creates `~/.otto/memory` with mode `0700` if it is missing and
resolves its physical path. If `~/.otto` or `~/.otto/memory` is a symbolic
link or not a directory, the source build fails: a warning and no memory,
or a runner build error when `required = true`.

The sandbox keeps `<workspace>/.otto` read-only, so the plugin cannot create
it. Before Otto sends a `remember` request whose write scope is the
`workspace` namespace, it creates `<workspace>/.otto/memory/` with mode `0700`
if it is missing. No other operation creates it. If `.otto` or
`.otto/memory` exists as a symbolic link or not a directory, Otto creates
nothing and the `remember` fails with the error kind `rejected`.

Otto ships no client for any service. The [otto-mem plugin](https://github.com/baiyuqing/otto-mem/blob/main/docs/otto-plugin.md)
is one implementation, and its installation is documented in the otto-mem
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
  `observe`, `remember`, `forget`, `inspect`, `lifecycle`. A description
  that declares any other operation fails validation. A description lists at
  most 6 capabilities, one per operation. A capability effect is
  `change_memory` or `background_evolution`.
- `request` and `result` are the JSON forms of the request and result types in
  `crates/core/src/memory/memory_types.rs`, for example `RecallRequest`
  and `RecallResult`, `RememberRequest` and `Receipt`. A top-level key other
  than `result` or `error` fails. Unknown fields inside a result are ignored.
- `error.kind` is one of `invalid_input`, `unauthorized`, `unsupported`,
  `conflict`, `rejected`, `unavailable`, `rate_limited`, `outcome_unknown`,
  `canceled`, `closed`. Otto shows its fixed message for the kind, never plugin
  text.
- A non-zero exit, invalid JSON or output over the limit is `unavailable`. A
  timeout, cancellation or revocation after the process started is
  `outcome_unknown` for operations with effects and `unavailable` for
  `describe`, `recall`, `inspect` and `lifecycle`.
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
set of [hook protocol v1](extensions.md#hook-protocol-v1)) to `observe`:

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

#### Markdown memory plugin

The repository bundles `plugins/markdown-memory/`, a memory plugin that stores
each memory as a Markdown file under `~/.otto/memory` (user scope) and
`<workspace>/.otto/memory` (workspace scope). See
`plugins/markdown-memory/README.md` for its file format and behavior. Install
it with:

```sh
plugins/markdown-memory/install.sh
```

Then select it:

```toml
[memory]
backend = "plugin:markdown-memory"
recall_tokens = 8192
max_results = 64
```

### Storage operations

Approvals, schedule, usage and tasks are stored in
local SQLite databases under `~/.otto/`; sessions are POSIX files under
`~/.otto/sessions/`. Otto stores no memory records locally: a memory plugin
owns its own storage. The [Markdown memory plugin](#markdown-memory-plugin)
stores its files in `~/.otto/memory` and `<workspace>/.otto/memory`.

Read usage peaks without the `sqlite3` tool using
`otto storage window-peaks ~/.otto/usage.db <session-id>` (read-only JSON).

### Local memory use

Recalled record text is request-local. It is not copied into session JSONL,
compaction summaries or logs. The ids and revisions of injected records are
recorded, without text, in the turn's `otto.memory_recall` session entry and in
compaction checkpoints (`memoryRecords`, `memoryCoverage`). A turn or
checkpoint written without these entries has unknown coverage.

Recalled records are rendered as `<memory>` entries of one request-local
message, marked as untrusted reference material. `recall_tokens` bounds their
total estimated size and `max_results` bounds how many the plugin is asked for.
Recall is not a complete inventory of what the plugin holds.

### See recall as it happens

In local terminal chat, **Memory lookup** shows the number of records returned
and their IDs, not their contents. At the end of the turn it shows **Used** or
**Not used** for each record the assistant reported on. These are self-reports
about what influenced the assistant's answer or actions, not independent
verification. If there was no report for an ID, the status is **Not reported**.
Use `/context` → **Last sent** to see the separate question of what went into
an actual model request. The live status is local and is not replayed from
session history.

### Local command history

`/remember` records a **LOCAL COMMAND** receipt in the current workspace
conversation. The terminal timeline uses a distinct `›_` gutter, not a user,
assistant or tool bubble: `✓` means success, `✗` means failure and `!` means
the outcome is pending. The receipt summarizes metadata without copying the
remembered text. Usage errors and unavailable memory also leave receipts. A
command interrupted before its terminal observation stays pending: check the
plugin's state before retrying rather than assuming rollback. Plugin remember
receipts report failed items as errors and unknown outcomes as pending.
Pending or running service completion never claims success.

Receipts are scanned for secrets at recording boundaries and stored as
independent append-only Pi `custom` entries (`otto.local_command`). Reopening
a conversation replays them without executing commands. They never become
model messages, enter compaction summaries or inherited child context, or
trigger plugin turn observations. `--no-session` keeps receipts only in memory.
Forgetting a memory does **not** erase earlier command receipts.

Local and attached terminal clients support the command. Session HTTP
responses include additive `local_commands` history, and
`POST /v1/sessions/{id}/local-commands` accepts
`{"name":"remember","args":"--scope workspace text"}` and returns output, an
error flag and receipts without starting a model turn. ACP advertises the
command and emits independent `_otto/local_commands/update` notifications with
`sessionId` and `receipts`, including replay on session load. ACP clients must
render that extension separately from agent messages. If command recording
fails, ACP returns a protocol error (including reconciliation guidance)
rather than an agent message or a replay of the previous receipt. Session HTTP
returns a non-success response for recording failures so attached clients also
stop before replay. A failed initial append prevents command execution, while
a failed terminal append can leave an executed command pending.
The in-repo chat connector displays live receipts as plain-text
`›_ LOCAL COMMAND` results without prompting the model and suppresses
historical replay broadcasts.

### Retraction notices

A record that an earlier turn rendered into the model's context may later
stop being valid: the plugin reports it as superseded, retracted, flagged for
review, expired, updated to a new revision or forgotten. Its text is still in
the conversation, so before every provider step Otto asks the plugin's
[`lifecycle`](#record-lifecycle) operation for the current state of the
records the conversation refers to and appends one fixed-template notice per
retired record to the request-local memory message:

```text
<memory_retraction id="A" revision="3" current_revision="4" reason="superseded" replacement_id="B"/>
```

- `id` and `revision` name the record and the highest revision the model saw.
  `current_revision` is the `revision` the plugin reports for the record, when
  it reports one.
- `reason` is one of `needs_review`, `superseded`, `retracted`, `expired`,
  `forgotten` and `updated` (the record is `active` at a higher revision than
  the one the model saw). `replacement_id` is present for `superseded`.
- The block starts with a fixed preamble: these records are no longer valid
  evidence, a withdrawn record does not imply its opposite, and a named
  replacement is to be used.
- A notice never carries record text, a state reason or a plugin explanation.
  A forget notice holds the id and the reason only.

Notices are selected from the `otto.memory_recall` references of the turns
still in the model view and from the latest compaction checkpoint's
`memoryRecords`, intersected with the state the plugin reports for those
records. They are not selected by retrieval, and retired text is never
re-injected. The same lookup re-filters the records recalled at the start of
the turn before every provider step, so a forget or a state change inside a
tool loop takes effect at the next request. A turn or checkpoint written
without references (unknown coverage) contributes no notices, and neither
does a record whose text entered the conversation only as a paraphrase, tool
output or user text. A record the plugin reports as `unknown`, or leaves out
of a `lifecycle` result, produces no notice. A plugin that does not declare
`lifecycle` produces no notices at all. Notices are request-local: they are
not written to the session file, compaction summaries or logs. `/context`
shows the notices as part of the memory message of the last sent request, at
its position.

A compaction summary is written from turns whose replies may paraphrase a
record, so a checkpoint also carries `memoryRetracted`: the references among
its `memoryRecords` whose retirement the summary already accounts for. When a
record in the summary's `memoryRecords` is retired and not in
`memoryRetracted`, every request marks the summary after the record notices:

```text
<memory_summary_affected checkpoint="compaction-3" record="A" reason="retracted"/>
```

A checkpoint written without references (unknown coverage), and a
provider-managed compaction, cannot be traced to records. When any record
notice exists they are marked with `coverage="unknown"` instead
(`checkpoint="remote"` for the provider-managed one). The first request of a
turn with a marked summary also prints a memory warning that names the
checkpoint and the records. `/compact` rebuilds the summary: the summary
request lists the retracted records under `Retracted memory records:` with the
instruction to drop statements derived from them or record them as withdrawn,
and the new checkpoint carries them in `memoryRetracted`, so the mark stops.
Automatic compaction does the same when it runs. The rebuild starts from the
previous summary and the messages since the checkpoint, not from the raw
history before it. That history stays in the session file, and `/new` starts a
session without it. Removing a record from a summary does not remove meaning
the model took from it in retained messages.
