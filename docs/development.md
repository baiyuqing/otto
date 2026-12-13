# Development guide

Read [`AGENTS.md`](../AGENTS.md) and the [code organization map](code-organization.md)
first, then use the relevant current contract below.

| Guide | Covers |
| --- | --- |
| [Contributor quickstart](development/quickstart.md) | A 10-minute path from fresh checkout to a safely scoped, verified change |
| [Architecture](development/architecture.md) | Seven named layers and their crates, package boundaries, modules inside `otto-assembly` and `otto-controller`, workspace/storage ownership, and lifecycle |
| [Workflow](development/workflow.md) | Branches, local checks, secret scanning, changelog and releases |
| [Testing](development/testing.md) | Test ownership, fault injection and Docker acceptance |
| [Implementation contracts](development/contracts.md) | Safety, approvals, plugins, agent implementation, capability descriptions and turn scheduling |

User-facing behavior belongs in the [user manual](user-manual.md), not in design
history. Git preserves removed documentation; retained design notes explain only
rationale that remains useful alongside these contracts.
