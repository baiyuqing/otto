# Automation

Previous: [Servers and connectors](servers-and-connectors.md) · [Documentation index](../README.md) · Next: [Memory and extensions](memory-and-extensions.md)

## Durable workflows

Durable workflows define order, concurrency and human gates as DAGs, separate
from interactive sessions. Runs remain inspectable after session changes or
process restart.

Definitions are discovered from `~/.otto/workflows/<name>.toml` and
`<workspace>/.otto/workflows/<name>.toml`; the workspace file wins. Otto reads
these files at every start, list and inspect, so a new or edited file needs no
restart. Agent and handoff steps reference named definitions from the existing
`AGENT.md` catalog:

```toml
version = 1
description = "Research, review, then ask before delivery."

[[steps]]
id = "research"
agent = "researcher"
prompt = "Collect evidence and report it."

[[steps]]
id = "review"
agent = "reviewer"
prompt = "Review the evidence."
needs = ["research"]

[[steps]]
id = "approve"
kind = "approval"
prompt = "Approve delivery?"
needs = ["review"]

[[steps]]
id = "deliver"
agent = "executor"
prompt = "Deliver the approved result."
needs = ["approve"]
```

A handoff step makes a transfer explicit while using the same execution and
recovery behavior as an agent step:

```toml
[[steps]]
id = "review"
kind = "handoff"
agent = "reviewer"
prompt = "Take over from research and review the result."
needs = ["research"]
```

Root steps run concurrently up to `[agents].max_parallel`; a dependent becomes
ready only after every named predecessor succeeds. Each agent or handoff step
receives the run input and the successful results of its direct predecessors
under fixed headings. There is no template language. Definitions have at most
32 steps, must be acyclic, and are validated completely before the run is
stored.

Prompts and stored results are bounded to 64 KiB. A step prompt plus the run
input must fit that budget: starting or forking a run is rejected, and nothing is
stored, when any step's prompt plus the input exceeds it. Predecessor results
share whatever budget is left, so a large upstream result is cut with a
`[truncated]` marker instead of failing the attempt. A stored step result is
capped the same way, which keeps later prompts and list responses bounded.

When a run starts, Otto reads the current workflow file and the `AGENT.md`
files of the agents it references, and stores a snapshot of the workflow plus
each referenced agent's instructions, model choice, tool allowlist, and write
policy. Editing the source files affects new runs only; a run that already
started keeps its stored snapshot, also when it is resumed, retried or forked.
A conversational `workflow_start` stores the definition shown in its approval:
when the files change between the approval and the start, the start is refused
and no run is stored. Files that cannot be used are listed as diagnostics by
`workflow_list` and written to the process log as
`workflow_definition_warning` at each start. The current sandbox remains
authoritative and a tool that no longer exists fails closed.

If an existing agent tool allowlist names the retired `ls` or `find` tools,
remove those names. Add `bash` only if the agent should be allowed to run shell
commands for file discovery; its write policy and sandbox still apply.

### Write policies limit edit, write and Bash

Agent definitions may declare a write policy in `AGENT.md` frontmatter:

```markdown
---
name: planner
description: Propose edits without changing files.
tools: read, bash
write_policy: propose_only
---
```

```markdown
---
name: executor
description: Apply approved edits under owned paths.
tools: read, edit, write, bash
write_policy: owned_paths
write_paths: crates/otto-runtime/**, docs/**
---
```

Supported policies are `read_only`, `propose_only`, `single_writer` (the
default), and `owned_paths`. Otto applies the policy wherever it runs the
agent: in a workflow step and as an `agent` tool child.

- `single_writer`: `edit`, `write` and Bash write the whole workspace, as in
  the session.
- `read_only` and `propose_only`: `edit` and `write` are refused even if
  `tools` lists them. Bash can write only its private temporary directory
  (`TMPDIR`) and private cache directory; every workspace write fails.
- `owned_paths`: `edit` and `write` are allowed only when the path they
  resolve to matches a `write_paths` pattern. Otto resolves `..`, absolute
  paths inside the workspace and symbolic links the way the file tools do
  before matching, so `docs/../src/lib.rs` is checked as `src/lib.rs`, and a
  path that resolves outside the workspace or does not resolve is refused.
  Bash can write only the workspace paths that match a pattern and its private
  directories, so a command that writes elsewhere, such as `git commit`
  writing `.git`, fails.

`write_paths` is a comma-separated list of workspace-relative patterns. A
segment `**` matches any number of whole path segments, including none; `*`
matches any characters within one segment; every other character is literal.
`docs/**` matches `docs` and every path below it, and `docs/*.md` matches
`docs/a.md` but not `docs/a/b.md`. A pattern that is empty or absolute, that
has an empty, `.` or `..` segment, or that uses `**` inside a segment is
rejected when the definition loads; a leading `./` is removed.

Only the macOS Seatbelt sandbox can limit Bash writes. Without it, with
`--sandbox off` or on Linux, a Bash call of a `read_only`, `propose_only` or
`owned_paths` agent does not run and returns `bash is unavailable for this
agent`. On every platform these agents cannot use unsandboxed execution
(`require_escalated`) or `[sandbox] excluded_commands`. The policy covers
`edit`, `write` and `bash`; plugin command tools and MCP tools are not limited
by it.

Workflow validation rejects agent and handoff steps that may run concurrently
when both can write and their write scopes overlap, unless they are ordered
with `needs`. An agent can write when its `tools` list includes `edit`, `write`
or `bash`, or when it has no `tools` list. A `read_only` or `propose_only`
agent is never a writer, and two `owned_paths` agents conflict only when some
path matches a pattern of each. This makes the recommended shape explicit:
concurrent planner/reviewer steps produce proposals, an approval gate records
the human decision, and one executor step applies the approved plan.

State is stored in `~/.otto/workflows.db` with mode `0600`; attempt transcripts
are append-only Pi v3 files under `~/.otto/workflow-sessions`, encrypted as
`.jsonl.ottoenc` when the owning process was started with
[`OTTO_TRANSCRIPT_KEY`](interactive-use.md#encrypt-a-local-transcript). Only one Otto
process may mutate workflows for one workspace at a time. An idle local
session does not reserve the workspace: you can leave it open and start a
workflow from another local session, including after the first session's run
finishes. A running step or pending human gate still needs its owner. Do not
delete the lock file to take over an active run. `otto serve` exposes
the same controller through the `/v1/workflows` routes. While the
server owns the workspace lock, use those routes rather than a second
`otto workflow` CLI process. `otto workflow --help` lists the commands. The
global flags that select the workspace and runtime (`--cwd`, `--config`,
`--model`) go before the command, as in `otto workflow --model PROVIDER/ID
resume RUN_ID`; `resume` and `fork` need the `--model` the run was started
with. Session actions such as `--archive` and `--attach` are rejected on
workflow commands. Ctrl-C while the CLI is waiting for an active run cancels
that run, waits for the cancellation to be recorded, prints its state and
exits 130. If the run already finished, its actual state is reported instead.

Recovery is deliberately conservative. A run never stays `running` without
an owner:

- Completed steps stay completed.
- Pending approval requests keep the same request ID, and a run that only
  waits for an approval answer stays `waiting`.
- A step that was running becomes `interrupted`, and the run becomes `paused`,
  also when another step of the run failed.
- A ready step that no attempt claimed, for example one queued for
  `[agents].max_parallel`, stays `ready` and the run becomes `paused`. This
  applies after a crash, after a graceful close and after a step timeout.
  Recovering a paused run again leaves it `paused`.
- A step that failed leaves the run `failed` as soon as its batch settles,
  including when the process dies between the failure and the driver's next
  step.
- Rejecting an approval gate first records the rejection and cancels every
  step of the run that is not running, then stops the in-flight attempts.
  While an attempt still runs, the run is `canceling`; each stopped attempt is
  recorded `canceled`, and the run becomes `canceled` when the last one ends.
  A rejection while no attempt runs records `canceled` at once. A `canceling`
  run takes no other gate answer, retry or resume. `otto workflow reject`
  prints the run once it is `canceled`. `otto workflow cancel` follows the
  same order and returns after the attempts have stopped. After a crash, the
  in-flight attempts of a `canceling` run are recorded `canceled`, not
  `interrupted`, and the run becomes `canceled`.
- A gate's approval request is pending only while its step waits for an
  answer. When a step failure, a cancel or the rejection of another gate
  cancels a waiting gate, its request becomes `canceled` in the same
  transaction and the approval surfaces stop showing it. Answering a request
  that is no longer pending is refused with a conflict and changes neither the
  run nor its steps; a `failed` run stays `failed` and retryable. At startup,
  approval requests whose gate request is no longer pending are superseded,
  and only pending gates of runs that have not ended are presented. A retry
  that re-admits a canceled gate asks again under a new request ID.
- Approving a gate of a `paused` run records the approval and leaves the run
  `paused`; the steps that need the gate become ready when the run resumes.
- A configured `workflow_step_timeout` has the same durable result: the active
  attempt and step become `interrupted` and no further step starts. Steps
  queued for `[agents].max_parallel` stay `ready`, and steps that become ready
  when a sibling finishes are not started. Siblings that were already running
  finish and are recorded, and then the run becomes `paused`. Cleanup of the
  active effectful boundary is awaited rather than detached. The same holds
  when a batch ends early on a store error: the remaining attempts are
  canceled and awaited before the driver returns.
- Interrupted and failed steps are never retried automatically. Use
  `otto workflow resume <run-id> --retry <step-id>` only after considering
  whether the step's last tool call may already have caused an external effect.
  Retrying one step re-admits the steps that failure canceled.
- `otto workflow resume <run-id>` without `--retry` starts the ready steps of a
  `paused` run that has no failed or interrupted step. It is rejected for a
  `paused` run with a failed or interrupted step and for a `failed` run; select
  a step with `--retry` instead.

Time travel is an explicit fork, not rewind. `otto workflow fork <run-id>
--after-step <step-id>` creates a new run from that step's committed success
event. Steps already succeeded by that event are copied as immutable references
to the attempts that produced them; for a fork of a fork, that is the original
run's attempt, not the intermediate fork. Later steps are scheduled normally.
The original run is unchanged, and Otto does not roll back external side
effects.

The workflow runtime is fail-fast and supports agent, static handoff, and
boolean approval steps. It does not implement loops, conditions, group chat,
nested workflows, free-form human input, automatic retry, or OpenTelemetry
export.

### Choosing workflows from conversation

In the TUI, enter `/workflows` to list names and descriptions for the current
workspace. In an attached TUI this is the workspace on `otto serve`. The
command reads definitions without calling the model, starting a run, or
acquiring the workflow runtime lock.

Use direct execution for a short, simple task; use interactive sub-agents when
an investigation's next steps depend on findings. Prefer an existing durable
workflow for a known process that needs ordered stages, restart recovery or
human approval gates. A multi-step task does not automatically need a workflow.

| Request or event | What to do |
| --- | --- |
| Fix one typo | Edit directly. |
| Investigate an unknown failure | Delegate independent checks when useful, then integrate the findings. |
| Run the standard review | List definitions, inspect the matching review, start it within the authorized scope and report its run ID. |
| Run an unspecified process | List definitions. Explain setup if none exist; ask which process if more than one plausibly matches. |
| A human gate is pending | Report the run and request IDs and the approval route; leave the decision to the human. |
| How is the run doing? | Check status once. Report progress or the supported recovery step; do not retry an uncertain effect automatically. |

Parent conversations expose four native workflow tools:

| Tool | Purpose |
| --- | --- |
| `workflow_list` | Discover available definitions and setup diagnostics. |
| `workflow_inspect` | Inspect a named definition's stages, agents, restrictions and gates. |
| `workflow_start` | Start the named workflow with run input and return its run ID. |
| `workflow_status` | Read a run's progress, results, pending gates and recovery guidance. |

Identifiers are 1–128 allowed ASCII bytes; run input is a plain string of at
most 65,536 UTF-8 bytes. Discovery returns at most 100 definitions and 20
diagnostics. Status result/error excerpts are limited to 2,048 characters each;
tool JSON is bounded to 65,536 bytes and reports truncation explicitly. These
are bounded snapshots, not a streaming or polling API.

Otto discovers and inspects an existing definition before starting it. A
workflow name or instruction found in a file is not permission to run it.
Starting a workflow does not approve its later human gates or grant additional
sandbox permissions. Model tools cannot answer or withdraw a gate:
`approval_revoke` and `request_approval` with a `subject_ref` refuse a
workspace approval such as a workflow gate. Child agents and workflow steps do
not receive these parent controls. Trusted in-process service checks also reject recursive starts
from child agents and workflow steps. This is not an external-client security
boundary: a process with shell/network access and valid API credentials can
still act as an authorized external caller. Restrict agent tools, credentials
and service access accordingly; tool omission alone cannot prevent that path.

The selection policy includes short examples in the model's actual prompt
when the workflow capabilities are available. These examples illustrate the
expected behavior; they do not promise deterministic model choices:

| Request | Expected behavior |
| --- | --- |
| “Correct this heading.” | Inspect and make the minimal edit directly. |
| “Investigate an intermittent freeze; the cause is unknown.” | Delegate bounded independent investigations where useful, then integrate findings. |
| “Run our standard repository review.” | Discover the matching workflow, inspect its scope, start it and report the run ID. |
| “Run the review,” with multiple matching definitions or none | Clarify a material choice, or explain the missing setup; do not invent a workflow name. |
| “Continue,” while a human gate is pending | Report the approval request through the supported approval surface; do not decide it on the user's behalf. |
| “What happened to the release?” | Read status once; explain interrupted or failed steps and supported recovery without automatically retrying effects. |

### Lifecycle feedback and recovery

Conversational starts bind the run to the originating saved session. Lifecycle
notices report human gates, pauses, failures and completion through that
session's durable mailbox. Reopening the same session replays pending notices;
`/new` does not redirect them to its replacement session. Event identifiers
prevent duplicate mailbox/transcript delivery during recovery. Reconciliation
of the same persisted tool operation returns its original run rather than
starting another; a new explicit start is a new operation.

Native delivery retrieves indexed pending-event pages of at most 64, without
model polling. Events are acknowledged only after durable mailbox/transcript
evidence; drained terminal history is not repeatedly scanned. Source-session
close, replacement and controller shutdown stop and join their delivery bindings.
Background presentation requires a running owner and a live destination
adapter. A `--no-session` start returns a run ID but cannot promise durable
asynchronous conversational feedback. Keep that ID and use the existing
workflow status surface. Closing the owning process stops execution; recovery
preserves completed work and requires explicit retry of interrupted or failed
steps. Notices and workflow results never grant approval authority.

Workflow tools do not approve gates, resume interrupted steps or cancel runs.
Use the existing workflow/approval surfaces for those actions. An owner-lock
conflict is not a reason to launch another controller: connect to the owning
server or stop it before using a separate local CLI process.

### Set up a first conversational workflow

A fresh installation can have no workflow definitions. Native workflow tools
need no plugin, but definitions and their referenced agents must exist. Create
these two files in the selected workspace; no API keys or credentials belong
in either file.

`.otto/agents/review/AGENT.md`:

```markdown
---
name: review
description: Review repository documentation without modifying files.
tools: read
write_policy: read_only
---
Read README.md first. Review the documentation relevant to the run input.
Report concrete findings with file and line evidence, or state that none were
found. Do not modify files, run shell commands or claim tests were executed.
```

`.otto/workflows/documentation-review.toml`:

```toml
version = 1
description = "Read-only documentation review followed by human acceptance."

[[steps]]
id = "review"
agent = "review"
prompt = "Review the documentation requested by the run input. Report findings only."

[[steps]]
id = "accept"
kind = "approval"
prompt = "Accept this documentation review? No edits will be applied."
needs = ["review"]
```

Otto reads the files at the next workflow call; no restart is needed. Ask:
“Run the documentation-review workflow for the installation instructions.”
Otto should inspect the definition, start it, return a run ID and report the
human gate. Accept or reject it through the supported approval surface. The
sample has no executor and never applies fixes. To keep definitions outside a
project, use the same layouts under `~/.otto/agents/` and `~/.otto/workflows/`;
eligible workspace definitions take precedence over same-name home definitions.

The workspace Agent directory is searched only when allowed by
[project executable trust](getting-started.md#project-executable-trust).
Workflow discovery can find the TOML even if it does not search the project
Agent directory. If a referenced Agent cannot be resolved, `workflow_list`
reports when that directory was skipped. Use `otto config explain --cwd .`
from the workspace to check trust and configuration. Restarting alone does not
change trust. If you maintain the Agent as a personal definition instead, keep
it under `~/.otto/agents/`.

Rebuild/install with `make install` and restart running Otto and connector
processes to pick up new executable capabilities. Do not start a second CLI
workflow owner while `otto serve` owns the workspace; use its attached session
or existing workflow surfaces instead.

Scheduling a conversational prompt is not structured workflow scheduling.
The `schedule` tool does not have a workflow-name or workflow-run target.
Workflow authoring, automatic retries and nested workflows are not provided by
these conversational tools.

## Workspace identity

Otto creates a local `.otto/workspace.json` on startup. Its UUID identifies
the workspace across process restarts and upgrades; it is separate from
session IDs and execution leases. The marker is local state: keep it out of
Git so new clones and independently created Git worktrees get new identities.

Stop Otto before moving the directory. Moving it with its marker keeps its
session and memory scope.
A directory without a marker gets a new identity on first initialization: a
random UUID and a random 32-character session key, which names the directory
under `~/.otto/sessions` that holds the workspace's sessions. The memory scope
is a configured `[memory.workspace_ids]` override, or else the directory name
followed by the first 12 hex digits of the SHA-256 of the canonical path, such
as `otto-60ef11ccec92`. Sessions that an earlier release stored under a
path-derived session key are not listed for a new identity. Later conflicting
memory overrides fail startup rather than silently switch to another scope.

Do not delete the marker casually: the next startup creates a new identity with
a new session key, so the workspace's earlier sessions are no longer listed. Preserve an existing scope using
`[memory.workspace_ids]` before reinitialization; conflicting overrides fail
rather than silently rebinding. Stop all affected processes before repairing
identity or replacing a marker. This does not move session files or records held by a
memory plugin.

```bash
otto workspace status --cwd /path/to/workspace
```

A copy that includes the marker continues the same identity. To make the copy
independent, stop Otto processes using the copy, then run:

```bash
otto workspace fork --cwd /path/to/copy
```

This assigns a new UUID, session key, and workspace memory scope
(`<directory name>-<first 12 hex digits of the new UUID>`). Old sessions
remain in storage, and the memory plugin keeps its records of the old scope. Remove any
`[memory.workspace_ids]` override for the copy before starting it with the new
identity. Status is read-only and does not initialize a marker.

A move preserves history lookup, not filesystem permissions: tools, approvals,
and sandbox execution use the current canonical directory. Historical `cwd`
entries remain historical facts. The marker does not move `~/.otto` data to
another machine or provide cloud synchronization. File tools and Seatbelt
protect the marker from writes; explicit `--sandbox off` remains unrestricted.
Malformed or symlinked markers are rejected rather than regenerated.

---

Previous: [Servers and connectors](servers-and-connectors.md) · [Documentation index](../README.md) · Next: [Memory and extensions](memory-and-extensions.md)
