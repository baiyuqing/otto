# Automation

Previous: [Logs and diagnostics](observability.md) · [Documentation index](../README.md) · Next: [Memory](memory-and-extensions.md)

## Agent definitions: tools and write policies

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
write_paths: crates/assembly/**, docs/**
---
```

Supported policies are `read_only`, `propose_only`, `single_writer` (the
default), and `owned_paths`. Otto applies the policy wherever it runs the
agent: as an `agent` tool child.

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
contains a backslash or a control character, that has an empty, `.` or `..`
segment, or that uses `**` inside a segment is rejected when the definition loads; a leading `./` is removed.

Only the macOS Seatbelt sandbox can limit Bash writes. Without it, with
`--sandbox off` or on Linux, a Bash call of a `read_only`, `propose_only` or
`owned_paths` agent does not run and returns `bash is unavailable for this
agent`. On every platform these agents cannot use unsandboxed execution
(`require_escalated`) or `[sandbox] excluded_commands`. The policy covers
`edit`, `write` and `bash`; plugin command tools and MCP tools are not limited
by it.

## Durable workflows

A workflow is a repeatable multi-step job written in a subset of
[Argo Workflows](https://github.com/argoproj/argo-workflows) YAML. Put each
definition in `<workspace>/.otto/workflows/<name>.yaml`:

```yaml
apiVersion: otto.dev/v1alpha1
kind: Workflow
metadata: { name: ship }
spec:
  entrypoint: main
  templates:
  - name: main
    dag:
      tasks:
      - { name: test, template: test }
      - { name: approve, template: gate, depends: test.Succeeded }
      - { name: notify, template: notify, depends: approve }
  - name: test
    tool: { name: bash, arguments: { command: "make test" } }
    retryStrategy: { limit: 2, retryPolicy: OnTransientError }
  - name: gate
    suspend: { prompt: "Ship it?" }
  - name: notify
    tool:
      name: mcp__chat__post_message
      arguments: { text: "shipped", idempotency_key: "{{node.idempotencyKey}}" }
```

A template sets exactly one of `agent` (a sub-agent, optionally a named
`AGENT.md` definition), `tool` (one registered tool called without a model:
`bash`, `web_fetch`, `mcp__<server>__<tool>`), `suspend` (a human gate), `dag`
or `steps`. Supported Argo fields are `depends`/`dependencies`, `when`,
`withItems`, `withParam`, `continueOn.failed`, `inputs`, `outputs.parameters`
with `valueFrom.jsonPath`, `retryStrategy`, `timeout`, `parallelism`,
`activeDeadlineSeconds`, `onExit` and `templateRef` to a `WorkflowTemplate`
file in the same directory. Any other field, such as `container`, `script` or
`artifacts`, is rejected. Variables are `{{workflow.parameters.x}}`,
`{{inputs.parameters.x}}`, `{{item}}`, `{{tasks.t.outputs.result}}`,
`{{workflow.status}}` and `{{node.idempotencyKey}}`; a substituted value is
never parsed again, and in `tool.arguments` it is placed inside JSON strings
only. Definitions from the earlier TOML format are not read.

Run and control workflows from the terminal, the model or the HTTP API:

| Action | Terminal | Model tool | `otto serve` |
| --- | --- | --- | --- |
| Check a definition | `otto workflow validate NAME` | — | — |
| Submit | `otto workflow submit NAME -p k=v [--idempotency-key K]` | `workflow_submit` | `POST /v1/workflows` with `Idempotency-Key` |
| Inspect | `otto workflow list`, `get RUN_ID` | `workflow_list`, `workflow_get` | `GET /v1/workflows[/{run_id}[/events]]` |
| Answer a waiting step | `otto workflow decide RUN_ID STEP approve` | `workflow_decide` | `POST /v1/workflows/{run_id}/decisions` |
| Stop | `otto workflow stop RUN_ID` | `workflow_stop` | `POST /v1/workflows/{run_id}/stop` |

Runs are stored in `~/.otto/workflow-runs.db` and execute while a TUI, a REPL
or `otto serve` is open on the workspace. Submitting from the model asks for
consent, and every step's tool calls still follow the approval policy and the
sandbox.

Background runs stay visible. In the TUI and REPL they run in the open
session: a tool step that needs approval shows the usual approval prompt, and
a waiting `suspend` step or a finished run appears as a `[workflow]` notice
with the bell. `otto serve` runs them in a pinned session named
`workflow worker`, so the same approval requests appear in
`GET /v1/approvals` and its change stream, and the notices reach clients that
follow session notices. An approval nobody answers expires after 10 minutes;
the step then fails and follows its retry rules.

Robustness rules:

- A submit with the same idempotency key and the same request returns the
  original run; the same key with a different request is a conflict.
- `decide` and `stop` accept `expected_revision`; repeating an applied
  decision or a stop is a no-op, a conflicting one is rejected.
- Each attempt is recorded before it starts and has its own
  `{{node.idempotencyKey}}`. Transient failures (timeouts, connection errors,
  429, 5xx) retry with backoff under `retryPolicy: OnTransientError`.
- One process drives a run at a time, through a lease with a heartbeat. When
  Otto stops or crashes, another process takes the run over after the lease
  expires. An attempt that never started, or whose tool is read-only or
  idempotent, runs again with the same key. Any other attempt with an unknown
  effect is marked interrupted and the run pauses until a person chooses
  `retry`, `skip` or `fail`.

See `examples/workflows/` in the source checkout for complete examples.

## Workspace identity

Otto creates a local `.otto/workspace.json` on startup. Its UUID identifies
the workspace across process restarts and upgrades; it is separate from
session IDs and execution leases. The marker is local state: keep it out of
Git so new clones and independently created Git worktrees get new identities.

Stop Otto before moving the directory. Moving it with its marker keeps its
session and memory scope.
A directory without a marker gets a new identity on first initialization: a
random UUID and a 32-character session key (the UUID without hyphens), which
names the directory under `~/.otto/sessions` that holds the workspace's
sessions. The memory scope
is a configured `[memory.workspace_ids]` override, or else the directory name
followed by the first 12 hex digits of the SHA-256 of the canonical path, such
as `otto-60ef11ccec92`. Later conflicting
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

Previous: [Logs and diagnostics](observability.md) · [Documentation index](../README.md) · Next: [Memory](memory-and-extensions.md)
