# Development contracts

[Development guide](../development.md) · [Architecture](architecture.md) · [Testing](testing.md)

## Secrets, safety, and documentation

- API keys come only from environment variables; never add `--api-key`.
  ChatGPT credentials come from `otto login`. Connector secrets come from the
  environment variables named by `connect.toml`, not literal config values.
- Never put credentials/auth headers in config, fixtures, sessions, logs, docs,
  tests or skills. Redact errors/examples. Connector logs must not expose chat
  messages or SDK payload/connection URLs containing secrets.
- New session recording copies use best-effort credential detection in addition
  to known-value redaction; live tool arguments stay separate. See the
  [recording boundary and rule provenance](credential-detection.md).
- File tools reject workspace/skill-directory escapes after canonical-path and
  symlink validation. Reuse pinned filesystem operations.
- Bash goes through the native sandbox and starts in the selected workspace;
  only explicit `off` is unsandboxed. Never describe Linux as sandboxed.
- Skill/repository content is untrusted instruction text, not security authority.
- Document implemented/tested behavior only. Keep examples aligned with CLI
  flags, schemas and tests; remove superseded instructions. Follow
  [verification](workflow.md#local-verification) and [changelog](workflow.md#changelog)
  rules rather than duplicating them in other guides.

### Unified approval contract

`otto-core::approval` owns neutral requests, choices, scopes and separate
human/application states. Native `approval` owns `approvals.db` and one decision
authority shared by parent/child registries, HTTP, ACP and terminal clients.
Models may request, query or withdraw approvals; they cannot decide them.

Approval content is **not secret-scanned**, including titles, reasons, details,
feedback, review context and reviewer output. It may be displayed/persisted;
callers must not include real secrets. Structural/size validation, permissions,
policy and human checkpoints remain enforced. Non-approval secret protections
are unchanged.

`ApprovalSettings { policy, reviewer, revision }` separates sandbox permissions
from policy. `/permissions manual|auto|yolo` applies presets; `/permissions
policy|reviewer` and revision-checked APIs expose separate controls. Only
admitted user actions may change settings/rules. Children inherit their root's live settings; unrelated
workspace requests cannot borrow them.

- Confined operations execute directly. `never` rejects additional authority.
  AUTO reviews eligible session-owned operations; explicit checkpoints,
  questions and security permission changes still require
  a person. User/managed rules precede isolated review: deny > ask > allow.
- Shell prefix matching parses every simple command with tree-sitter-bash.
  Allow requires a fully static list/pipeline with every segment matching;
  deny/ask may match any segment. Do not authorize a compound command using
  only its first executable, or confuse sandbox exclusion with effect approval.
- `otto-approval/src/reviewer.rs` owns the `ReviewProvider` contract and immutable `ReviewContext`; `otto-assembly/src/approval_review.rs` implements it with an isolated agent.
  It assesses the exact operation against root user evidence and accepted
  instruction versions; generated child prompts/rationalizations are not
  authorization. It never executes operations or mutates approval storage.
- Review limits are 64 KiB input, 2 KiB output, 30 seconds and four concurrent
  reviews. Missing/oversized context or provider failure requires user action.
  Recheck settings, evidence/policy digests and revisions at decision commit,
  and domain targets before dispatch. Legacy requests without review metadata
  remain human-required.
- Prepare authority before dispatch, bound to logical operation, exact arguments
  and domain version. Commit decisions/events together. Application claims use
  process identity; never steal a live owner's work. Review lease expiry allows
  re-review, not replay of an unknown operation effect.
- Reconcile domain effects through canonical receipts (config previews, vetted skills). Never automatically replay uncertain external
  actions. Creation/decision and review/application states remain distinct.
- Confirmation/rejection forces a new provider step: later calls in the same
  batch get `NotStarted`. Skill proposals fail closed if approval composition is
  absent. Journal references/digests are not copies of review text.

HTTP exposes durable requests, decisions/withdrawals and resumable events. ACP
uses permission requests for tools, negotiated elicitation for confirmation and
`_otto/approvals/*` for queues. MCP uses the same native authorization boundary;
unadvertised inbound elicitation is never authorization.

`presentation_origin` is passive delivery metadata, not authority: `Scope`
controls listing/decision. Producers snapshot exact `otto_session::origin::Origin`; an
originless background request is discoverable, not an inferred broadcast.
Connector cards/commands require an exact admitted chat and request/version.
Feedback reaches waiting models and non-TUI clients; TUI has no feedback field.

TUI presenters are centered panels over the session, never full-terminal
replacements. Decisions share a horizontal row, default to left-side
Approve/Accept and use Left/Right. Read-only document clicks do not steal action
focus. Successful decisions close immediately; pending requests appear in
creation order. Esc leaves a request pending and `/approve` reopens it.

### Agent self-help and approval conversations

`otto-controller/src/otto_tool.rs` serves the embedded canonical manual and actual runner definitions.
`otto_controller::approval_control` uses an isolated transcript with only help/query/
withdraw/queue tools while the original request waits. It cannot grant or run
task tools. The original runner alone writes dialogue from its inbox. Bind the
dialogue to the exact session/request; withdrawal cannot affect a newer one.

### Sandbox network approvals

`sandbox_network_destination` requests `Consent` for one confined Bash call
and one canonical DNS host and port. Bind the entire call to the decision;
retain any command-effect details. It never implies escalation. Only explicit
human decisions selecting the offered `network_session` or `network_always`
option may extend the grant. Session state belongs to `SharedSession`; only
`network_always` can amend the exact destination list in configuration. A
plain approval or automatic decision is one-shot. The driver rejects the
requested grant unless the active filtered policy permits
asking and the domain is not denied. Neither log messages nor proxy denials
are authority to retry a command.

### Sandbox read approvals

`sandbox_read_path` requests persistent read access to one absolute existing
path that the sandbox read denylist covers (otherwise the tool returns `path is
already readable; run the command without sandbox_read_path`), with a
justification and `use_default` permissions. This durable authority always
requires a person. Bind canonical path and exact command to the session's
latest approval, separately from unsandboxed grants. Apply the backed-up config
amendment and sandbox reload before one confined retry; reload failure rolls
back, and denial/cancellation discards the request. Changed canonical paths
require new approval. Attached clients disclose persistence (`read_path` metadata;
ACP `allow_always`) and preserve callback admission checks.

The `bash` capability description states: `Sandboxed commands read every path
except the sandbox read denylist (credential and personal-data locations)`. The
`sandbox_read_path` description states: `Request user approval to permanently
allow reading one absolute existing path that the sandbox read denylist covers,
before running this command inside the sandbox`. Update both texts when the
denylist model in `otto-sandbox/src/read_denylist.rs` changes.

## Plugin execution contracts

Core `config::plugins` owns schemas and `agent::hooks` owns the optional async
port/session lifecycle. Hooks run before dispatch so rewritten arguments pass
child write policy, validation and exact-argument authorization. `otto-plugin`
owns pinned discovery, immutable resource digests, sandboxed commands and offline
JSON Schema validation; parent and child agents use the same composed runtime.

Before hooks can deny, never grant authority. Bound command input/output and
clean up process groups. Project roots, declarations and resources participate
in executable trust: recheck at effects and cancel commands if source/authority
changes. Preserve original operation facts and append argument/original-result
audit entries before exposing transformed output. Hook effects prohibit automatic
crash replay even for an otherwise read-only tool. Session hook state survives
runner replacement. Async graceful close awaits session-end hooks; synchronous
close starts bounded cleanup; crashes promise no delivery. See
[hooks and custom tools](../manual/extensions.md#hooks-and-custom-tools).
Plugin memory is the only memory source. It adds a versioned command/serde
compatibility surface, including the optional read-only `lifecycle` operation,
and a registry downgrade constraint; see the retained
[protocol decisions](../specs/2026-10-20-memory-provider-plugin.md).

## Agent implementation contracts

Apply to every feature, fix and refactor:

- Keep cohesive domain names, explicit entry points, adjacent tests and one-way
  dependencies. Inject shared behavior at the composition root; avoid global
  state and frontend-specific copies of shared use cases.
- Define valid states, ownership/mutation, concurrency/cancellation, errors and
  compatibility in types and focused docs. Validate at trust boundaries. Extend
  existing patterns with the smallest cohesive change; add abstractions only at
  real consumer boundaries.
- Turn invariants into fast offline architecture/contract checks identifying
  the broken rule. Update code, schemas, tests and canonical docs together.
  Keep agent instruction files short navigation maps, not duplicate inventories.
- Release builds use `panic = "abort"`: a panic runs the panic hooks and ends
  the process without running `Drop`. Cleanup that must happen on a crash
  belongs in `cli::panic_cleanup`, not only in a `Drop` guard; register child
  processes with `otto_process::child_fence::Children` so the hook can kill them.
- Execution diagnostics are out-of-band typed metadata, never request/response/
  tool bodies, raw errors, ordinary stderr or model history. Native private
  rotating files consume the observer; wrappers preserve serialization, stream
  events and cancellation. `complete_observed` defaults to normal completion.
- `yields_turn` applies only to successful completed execution. Persist/settle
  the whole batch first; failures, approval replanning, notifications and steering
  take precedence. Wrappers preserve the declaration, custom executors default
  off, and output text never controls scheduling.

### Capability descriptions

The registry supplies the model's tool inventory and definitions. Put each
tool's usage, arguments and results in its definition, which sits in the
crate that implements the tool (`otto-file-tools`, `otto-shell-tool`,
`otto-web-tools`, `otto-session-tools`, `otto-model-tools` or a feature crate;
`otto-tool` holds only the `Tool` trait and the registry). Use conditional guidance
in `otto-assembly/src/prompt.rs` for rules spanning tools. `capability_update` notices also use
the registry. Child exclusions are defined in `otto-subagent/src/runner.rs`, and the
user manual documents current behavior.

Descriptions must be short, unambiguous and concrete: capability/when to use it;
input meaning/type/range/default/requiredness; success/failure output; limits,
persistence and approval effects. Avoid adjectives or redundant schema prose.

Adding/changing/removing/renaming a capability updates in the **same PR**:

1. Tool and schema field descriptions.
2. Conditional prompt policy and any related tools' descriptions/schemas.
3. `EXCLUDED_CHILD_TOOLS` when child availability changes.
4. Canonical user manual, including examples.

Tool names must pass `otto_core::tool::safe_prompt_tool_name` to appear in
capability update notices. Removing a capability removes every active
reference; renaming is removal plus addition. Check `git grep -w <name> --
crates docs`: remaining matches must be historical specs, absence tests,
compatibility code or unrelated words. The PR lists changed tool names and
corresponding description updates; missing updates block merge.

## Turn scheduling contract

`otto serve` and local ACP sessions run their queued turns, wake turns, restores
and claims through one `otto_controller::turn_scheduler::TurnScheduler`
(`crates/controller/src/turn_scheduler.rs`, driver task in
`crates/controller/src/turn_scheduler/driver.rs`). A frontend keeps its own
protocol and implements the `TurnHost` trait: `ServeHost` in
`crates/http-server/src/turn_runner.rs`, `LocalHost` in
`crates/acp/src/local_host.rs`. The TUI, the REPL and ACP attach mode do not use
it; an attached ACP session queues through the scheduler of `otto serve`. The
approved design and its rationale are in
[the turn scheduler spec](../specs/2026-12-13-turn-scheduler.md). The rules
below are the implemented behavior. A change to them updates this section, the
scheduler tests (`crates/controller/src/turn_scheduler/tests/`) and both
frontends together.

### Ownership and exclusion

- One scheduler belongs to one open session. `TurnScheduler::open` restores the
  session's saved queued inputs and starts one driver task. The scheduler closes
  when `close` is called, when the `stop` token given to `open` is cancelled, or
  when the last handle is dropped.
- At most one of these runs at a time: a claimed turn, a claimed compaction, a
  queued input and a wake turn. A claim (`claim`, `claim_when_idle`) is held by
  the frontend as a `Claim` guard for the whole turn or compaction, including
  the wait for an approval. The controller's own `Activity` still admits single
  steps and is unchanged, so operations that call the controller directly (model
  switch, fork, steering) are not claims.
- `claim` fails with `Busy` while anything runs, waits or is restored, or while
  a wake check is in progress. `claim_when_idle` waits for the scheduler to
  change state and retries, and returns `Cancelled` when its token fires.
- Dropping a `Claim` ends it, remembers its `input_id` (when it has an input id
  and a handle) for duplicate detection and makes a wake check due.

### Queue

- The queue holds at most 16 waiting inputs (`MAX_QUEUED`). Restored inputs
  count toward the 16. The restore itself has no limit: every saved input is read
  back, even when that makes the count exceed 16.
- `enqueue` checks in this order: closed, an `input_id` already tracked, an
  `input_id` already in the session transcript, the limit of 16, then idle. A
  duplicate is therefore answered even when the queue is full. A tracked
  `input_id` is one that waits, runs, or is among the last 256 finished inputs
  of the scheduler (`MAX_REMEMBERED_INPUTS`); the error `Tracked` carries the
  existing handle, so the frontend answers with the same turn. An `input_id` the
  transcript holds gives `Delivered`.
- An input accepted while nothing runs, waits or is restored starts at once and
  is not written to the journal. Any other input is saved in
  `<session-id>.turns.json` (`otto_controller::turn_queue`) before it is
  accepted, with its provenance marked as queued. The entry is removed after the
  input ran, or when it is cancelled.
- Order is first in, first out. Restored inputs run before every input this
  process accepted, in their journal order.
- A journal write that definitely failed returns `NotPersisted` and queues
  nothing. A write whose outcome is unknown (`PROMPT_COMMIT_UNKNOWN`) returns
  `CommitUnknown` and the input is queued in memory anyway, so it runs in this
  process. The frontend still reports the error, and a retry with the same
  `input_id` returns the queued item.

### Restore and wake checks

- Restored inputs are held until the first wake check ends. They are then
  released to the front of the queue in journal order, whatever the check's
  outcome: a wake turn that completed, no notification, a withheld wake (token or
  time budget), `PROMPT_ACTIVE`, or an error. The restore notice
  (`announce_restored_prompts`) is queued when they are released. When inputs
  were restored, the scheduler runs this first wake check before it starts any
  queued input.
- A wake check runs only when no claim, queued input or wake turn is running and
  no input waits. A wake check runs `Controller::prepare_wake` only when the
  notification mailbox is not empty. It runs after: the scheduler is created, a
  notification mailbox update, a sub-agent task update, every claim end
  (turn or compaction), every queued input end, every completed wake turn, an
  enqueue, a cancel, and a retry timer.
- While the driver runs a wake check, `Snapshot::checking` is true and `claim`
  returns `Busy`. The check has no `.await` of its own, and the change counter
  of `changes()` grows when it ends. `otto serve` waits at most 250 ms for a
  finished turn the scheduler still holds, or for a check with nothing running,
  before it starts a direct turn or a compaction, so a client that posts right
  after `turn_end` is not answered `409 turn_active` for that gap.
- If `prepare_wake` returns `PROMPT_ACTIVE` (the controller is busy with an
  operation that does not notify the scheduler), the check repeats after 1 s.
- A wake check or a wake turn that fails is reported through
  `TurnHost::wake_failed` and retried after 5 s, 30 s and 120 s: three retries
  after the first failure. After the third retry fails, no timer remains and the
  next trigger is an external event. Any external event (a mailbox or task
  update, a claim end, an item end, an enqueue, a cancel) and any completed wake
  turn reset the failure count to zero. A cancelled wake turn is not checked
  again by itself, because its notifications are still pending and would start
  it again.
- `TurnHost::run_wake` receives the `WakeOperation`. A serve wake turn has
  `trigger` `recovery` when `WakeOperation::resumes_interrupted_turn()` is true,
  and `task` otherwise. That value is fixed when the wake claim is made, so
  it is false when the session's automatic resumes are used up or a task is
  already active.

### Cancel and close

- `cancel_item(key)` removes a waiting or restored item: the journal entry is
  removed first, and when that fails the error is returned and nothing in memory
  changes. Then the item is removed and the host gets `Discard::Cancelled`. For
  a running item with that key it cancels the running turn's token. It returns
  the item's handle, or `None` for an unknown key.
- `cancel_all` clears the journal, cancels the running turn or compaction and
  discards every waiting and restored item with `Discard::Cancelled`. When the
  journal cannot be cleared, the running work is still cancelled, the queue
  stays and the `JournalError` is returned. `JournalError::commit_unknown()` says
  whether the outcome is unknown.
- `cancel_all_or_nothing` clears the journal first and, when that fails, changes
  nothing: the running turn is not cancelled, the queue stays and the
  `JournalError` is returned. Otherwise it does what `cancel_all` does. `otto
  serve` uses it for `DELETE /v1/sessions/{id}`, so a request answered `503`
  has no side effect. `cancel_all` keeps the running-work cancellation on a
  journal failure because ACP `session/cancel` must stop the active prompt.
- `close` refuses new inputs, cancels what runs, discards waiting and restored
  items with `Discard::Closed`, and ends the driver. It leaves the journal as it
  is, so the next open restores the saved inputs. `stopped()` resolves when the
  driver task has ended.

### Locks

- The scheduler's state is guarded by one `std::sync::Mutex` that is never held
  across an `.await`. No `TurnHost` method is called while it is held. The
  actions are decided under the lock and the host is called after it is
  released.
- Journal calls (`save`, `forget`, `clear`) and `Controller::has_input` run under
  the scheduler lock. They are blocking file I/O, kept there on purpose so the
  journal and the queue change together.
- A `TurnHost` method must not take a lock that a frontend holds while it calls
  the scheduler. `claim`, `enqueue`, `snapshot` and `changes` call only
  `TurnHost::changed`, so `otto serve` may call them while holding its session
  mutex, and `ServeHost::changed` only bumps the status version. `cancel_item`,
  `cancel_all`, `close` and dropping a `Claim` also call `discarded`, so
  `otto serve` calls `cancel_item`, `cancel_all` and `close` without its session
  mutex.

### Frontend rules from the ACP protocol

- `session/cancel` carries only a session id, so it calls `cancel_all`: it
  cancels the running turn and clears the whole queue, journal first. If the
  journal cannot be cleared the active prompt is still cancelled, the queued
  prompts stay, and ACP says so in a session message.
- A wake turn belongs to no `session/prompt` request. `LocalHost::run_wake`
  denies every approval and drops the turn's events, so a wake turn sends no
  `session/update`. Its reply reaches the client as one `agent_message_chunk`
  through the wake reply watcher.
- `session/prompt` first tries guidance admission
  (`Controller::admit_active_input_with_provenance`): the text is steered into
  the running turn, refused while an approval is pending, or found idle. Only an
  idle result calls `claim_when_idle`, which waits until nothing runs, waits or
  is restored.
- `otto serve` answers `409 turn_active` when a direct turn or a compaction
  cannot get its claim. It waits for an approval for `APPROVAL_TIMEOUT` and then
  denies it. The scheduler has no such timeout.

### What a new frontend implements

A frontend defines `Handle` (frontend data kept with each item; `()` when it has
none) and implements `TurnHost`:

| Method | Duty |
|---|---|
| `restored(prompt)` | Builds the handle for an input read back from the journal. |
| `run_queued(item, cancel)` | Runs one queued input to its end on the scheduler's task and returns `RunResult`. The scheduler already set the next input id and provenance on the controller. |
| `run_wake(wake, cancel)` | Runs the admitted `WakeOperation` to its end. Dropping the operation without running it releases its claim. |
| `discarded(handle, reason)` | An item ended without running (`Discard::Cancelled` or `Discard::Closed`). End its turn object or reply. |
| `changed()` | The scheduler's state changed. Take no lock the frontend holds while it calls the scheduler. |
| `wake_failed(error)` | Log a wake check or wake turn failure. The text is already redacted. `otto serve` logs `wake_turn_error` only for a failure with no turn (a check that failed, or a wake that failed before its turn began). A failure inside a wake turn is logged once, as `turn_error`. |

`run_queued` and `run_wake` return boxed futures so the driver task's own future
stays small. The frontend also maps `ScheduleError` (`Closed`, `Busy`,
`QueueFull`, `Tracked`, `Delivered`, `NotPersisted`, `CommitUnknown`,
`Cancelled`) to its own errors, and runs direct turns and compactions under a
`Claim`.
