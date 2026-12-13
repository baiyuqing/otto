# Automation

Previous: [Servers and connectors](servers-and-connectors.md) · [Documentation index](../README.md) · Next: [Memory and extensions](memory-and-extensions.md)

## Agent definitions: tools and write policies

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
write_paths: crates/otto-application/**, docs/**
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
has an empty, `.` or `..` segment, or that uses `**` inside a segment is
rejected when the definition loads; a leading `./` is removed.

Only the macOS Seatbelt sandbox can limit Bash writes. Without it, with
`--sandbox off` or on Linux, a Bash call of a `read_only`, `propose_only` or
`owned_paths` agent does not run and returns `bash is unavailable for this
agent`. On every platform these agents cannot use unsandboxed execution
(`require_escalated`) or `[sandbox] excluded_commands`. The policy covers
`edit`, `write` and `bash`; plugin command tools and MCP tools are not limited
by it.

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
