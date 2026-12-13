# Contributor quickstart

[Development guide](../development.md) · [Code organization](../code-organization.md) · [Workflow](workflow.md)

Use this page to get from a fresh checkout to a safe focused change. It is a
navigation and execution path, not a second architecture reference: ownership
lives in the [code organization map](../code-organization.md), and invariants
live in the linked development contracts.

## First 10 minutes

1. **Confirm the checkout and branch.** Run `git status --short --branch`.
   Use a development branch for features and fixes. See
   [development isolation](workflow.md#development-isolation-and-ownership).
2. **Read the instructions in scope.** Start with root [`AGENTS.md`](../../AGENTS.md),
   then read every `AGENTS.md` from the repository root to the directory you
   will edit. Deeper files add to the root rules.
3. **Route the change before searching broadly.** Use
   [Common change paths](../code-organization.md#common-change-paths) to find
   the owning crate and entry point. Follow the dependency direction in
   [layers](architecture.md#layers-and-the-dependency-rule); do not put behavior in a
   frontend merely because that is where it is observed.
4. **Trace one working path.** Read the public entry point, the implementation
   it calls, and the nearest tests. Search for symbols and behavior rather than
   reading a crate from top to bottom:

   ```bash
   rg -n 'TypeName|function_name' crates docs
   rg -n '#\[test\]|#\[tokio::test\]' crates/assembly crates/controller
   rg -n 'error text or user-visible phrase' crates docs
   ```

5. **Identify the contract before editing.** Decide which compatibility,
   persistence, approval, sandbox, storage, or frontend boundary applies. Start
   at [Architecture](architecture.md) and
   [Implementation contracts](contracts.md), then read only the relevant
   section.
6. **Choose verification up front.** Find the smallest test that exercises the
   behavior and note its command before changing code. Use
   [Testing](testing.md) and [Local verification](workflow.md#local-verification)
   for test ownership and command examples.
7. **Plan multi-step work.** Keep a local plan with the problem, decisions,
   progress and open limitations. Obtain explicit design approval before
   production code or tests when the change needs a new design or specification.

At this point you should be able to name the owner, entry point, invariant,
nearest test and focused verification command. If not, continue tracing before
editing.

## Find the owner quickly

Use the full [repository map](../code-organization.md#repository-map) when a
change crosses boundaries. The shortest routing rules are:

- I/O-free contracts belong in `otto-core`, the transcript record model, its Pi v3 encoding and the `Session` port in `otto-transcript`, the agent loop and the compaction orchestration in `otto-agent`, the compaction selection and summary request in `otto-compaction`, token size estimates in `otto-context-estimate`, the configuration schema and resolution in `otto-config`, and the turn event schema in `otto-events`.
- Pinned file operations belong in `otto-fs`, child process registry and process identity in `otto-process`, random bytes and hex identifiers in `otto-random`, outbound HTTP (TLS provider, SSE parser and framing) in `otto-http-transport`, the process log in `otto-log` and Herdr reporting in `otto-herdr`. A module that exactly one crate calls lives in that crate.
- SQL infrastructure belongs in `otto-storage`; domain schema and mappings stay
  with the domain owner.
- Session files and leases belong in `otto-session`. Workspace identity and the confined `Workspace` belong in `otto-workspace`.
- Native services, tools, persistence adapters, sandboxing and runtime assembly
  belong in `otto-assembly`. The session lifecycle shared by the frontends belongs in `otto-controller`.
- Terminal, HTTP, ACP and executable composition belong in their frontend crates:
  `otto-tui` (the TUI and the line REPL), `otto-http-server`, `otto-acp` and
  `otto-cli` (argument parsing, subcommands and process entry).
- Test fault doubles belong in `otto-faults`, never in shipped production code.

When behavior appears in several frontends, first look for a shared contract or
application service below them. Frontends should adapt shared behavior rather
than independently reimplement it.

## Make the smallest safe change

1. State the observable behavior and the invariant that must remain true.
2. Change the owning layer first; update callers only as required.
3. Add or update the nearest focused test. Reuse existing fixtures and fault
   seams instead of creating a parallel harness.
4. Keep wire formats and session history backward compatible. Keep session
   persistence append-only.
5. For model-callable capabilities, update implementation, schema, tests,
   short input/output descriptions and canonical documentation together.
6. Update the code organization map when ownership or an entry point moves.
7. Add a concise `Unreleased` changelog entry only for a notable user or
   contributor impact; follow the [changelog rules](workflow.md#changelog).

Do not widen a change merely to clean up adjacent code. Record unrelated issues
as follow-up work instead.

## Tight feedback loop

Run the cheapest useful checks while editing:

```bash
# Compile the executable and its dependency graph
cargo build -p otto-cli

# Run one crate, integration target, or module
cargo test -p otto-session
cargo test -p otto-cli --test version
cargo test -p otto-approval

# Format Rust after edits
cargo fmt --all
```

Prefer the focused command selected before the edit. `make check-fast` selects
checks from changed paths and is useful near completion. Full `make check` or
`make check-linux` is intentionally reserved for when it is requested. Tests
are offline by default; never use live provider credentials in tests.

Documentation-only changes need no new tests. Check links, paths, examples and
alignment with the owning code or test.

## Before handoff or PR

- Run `git status --short` and inspect the complete diff, including new files.
- Confirm the change is in the owning layer and respects crate dependency
  direction.
- Remove debug output, generated artifacts and unrelated edits.
- Check for machine-local paths, personal data, credentials and session/runtime
  state. Ignored files are not safe if already tracked.
- Run the focused checks and `cargo fmt --all` for Rust changes; report commands,
  results and failures accurately.
- Review whether capability descriptions, canonical docs and `CHANGELOG.md`
  must change.
- Before committing, use the shared pre-commit hook and verify the required
  `Signed-off-by` trailer as described in root `AGENTS.md`.

A change is ready when another contributor can identify what changed, why its
layer owns the behavior, which invariant protects it and which command verifies
it.
