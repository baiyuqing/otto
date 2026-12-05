# Repository rules

Read this file and the `AGENTS.md` files along the path you change; scoped rules
add to these. Use the [ownership map](docs/code-organization.md) and
[development guide](docs/development.md) for details instead of copying their
inventories here. Otto prefers `AGENTS.md` over `CLAUDE.md` and rejects an
instruction file over 16 KiB or combined instructions over 64 KiB.

New contributors and coding agents can follow the
[contributor quickstart](docs/development/quickstart.md) to route a change,
trace its contract and select focused verification.

Every Cargo crate under `crates/` must have a `README.md` explaining its
responsibility, boundaries, entry points, source layout and how to verify a
change. Add it with the crate. When a PR changes anything the guide describes,
update that guide in the same PR; for ownership transfers, update both guides
and the [ownership map](docs/code-organization.md). Internal edits that leave
the guide accurate need no README-only churn.

## Find the owner

| Change | Start here |
| --- | --- |
| I/O-free contracts, formats, agent loop | [otto-core](crates/otto-core/AGENTS.md) |
| Process-wide primitives: file driver, log, retry, URL parsing | [otto-platform](crates/otto-platform/AGENTS.md), `src/lib.rs` |
| SQL layer and SQLite driver | [otto-storage](crates/otto-storage/AGENTS.md), `src/lib.rs` |
| Fault-injection doubles for tests (test support) | [otto-faults](crates/otto-faults/AGENTS.md), `src/lib.rs` |
| Session files, writer lease, workspace identity | [otto-session](crates/otto-session/AGENTS.md), `src/lib.rs` |
| Native services, tools, persistence, sandbox | [otto](crates/otto/AGENTS.md), `src/runtime/startup.rs` |
| Terminal UI, REPL, login commands | [otto-terminal](crates/otto-terminal/AGENTS.md), `src/tui/mod.rs` |
| HTTP client of `otto serve` | [otto-client](crates/otto-client/AGENTS.md), `src/lib.rs` |
| HTTP routes and `otto serve` | [otto-server](crates/otto-server/AGENTS.md), `src/lib.rs` |
| ACP stdio and attach | [otto-acp](crates/otto-acp/AGENTS.md), `src/lib.rs` |
| `otto eval` development evaluations | [otto-eval](crates/otto-eval/AGENTS.md), `src/lib.rs` |
| Binary, commands, composition root | [otto-cli](crates/otto-cli/AGENTS.md), `src/run.rs` |
| User/contributor docs | [docs](docs/AGENTS.md) |

Dependencies between the crates, lowest first; a crate imports only crates
listed above it:

- `otto-core`, `otto-storage`: no workspace dependency.
- `otto-platform`: `otto-core`.
- `otto-faults` (test support): `otto-platform`, `otto-storage`. Linked only
  by tests and by the `fault-injection` feature of `otto`, never by a
  shipped build.
- `otto-session`: `otto-core`, `otto-platform` (tests also `otto-faults`).
- `otto`: `otto-core`, `otto-platform`, `otto-storage`, `otto-session`.
- `otto-client`, `otto-server`, `otto-eval`: `otto` and the crates below it.
- `otto-acp`: `otto-server`, `otto-client`. `otto-terminal`: `otto`,
  `otto-client`.
- `otto-cli`: all of them; `otto-eval` only with its `eval` feature.

A crate that uses a module of a lower crate imports that crate directly;
no crate re-exports another.

The browser client is in the separate
`otto-plus` repository; `chat-connector/` is a separate Go ACP client, not a
Cargo crate.
Only `claude`, `openai-compatible` and `chatgpt` providers are supported.

## Work and release boundaries

- For features/fixes, branch in `.worktree/<name>` under the primary checkout;
  never implement on `main`. Track multi-step work in ignored
  `.worktree/<name>.plan.md` with decisions, progress and limitations. Obtain
  explicit design approval when a design/spec is needed before code or tests.
- Keep session history append-only and compatible; use shared pinned filesystem
  operations for workspace/skill paths. Native Bash runs through `sandbox`;
  only explicit `off` is unsandboxed. See the
  [implementation contracts](docs/development/contracts.md#agent-implementation-contracts).
- Changes to model-callable capabilities must update their short input/output
  [descriptions](docs/development/contracts.md#capability-descriptions) in the
  same PR. Update affected code, schemas, tests and canonical docs together;
  record notable impacts under `Unreleased` per the
  [changelog rules](docs/development/workflow.md#changelog).
- Version files change only in release PRs via `make bump VERSION=X.Y.Z`, never
  in a feature/fix PR. Ship requested features enabled by default unless
  required user input (such as an environment key) is absent. The developer-only
  `otto-session/draft-encrypted-sessions` feature is a scoped exception, not a
  shipped chat mode: test it explicitly, but keep it out of default builds
  until format review, signed-Mac authorization, and the review of places
  that can persist or forward conversation text are complete. Revisit this
  exception when proposing a user-facing rollout.
- Keep API keys and chat secrets in environment variables, never tracked files
  or logs; ChatGPT credentials come from `otto login`.

## Commit identity and sign-off

- Every commit must carry the committer's `Signed-off-by: Name <email>`
  trailer. Use `git commit -s` (also when amending); verify the trailer before
  pushing. Sign-off is an attestation, not a GPG/SSH cryptographic signature.
- For this owner's commits, use `Yuqing Bai` and the owner's explicitly
  configured canonical email as both author and committer; do not guess the
  email or use tool identities such as `Claude` or `baiyuqing`. Other
  contributors must retain their own identities and sign off for themselves.
- Do not fabricate historical sign-offs. Rewriting historical identities
  requires explicit owner authorization and must preserve unrelated identities.

## Privacy and machine-local data: mandatory before every commit

- Never commit real machine-specific absolute paths or private directory names,
  including in documentation, specifications, tests, logs or generated output.
  Use repository-relative paths, `$HOME`, `<workspace>` or explicitly fictitious
  paths such as `/Users/user/project`; never copy the actual checkout path.
- Never commit local workspace identity/state, session transcripts, credential
  files, privacy-audit exports or history-cleanup backups. Review generated
  files before staging; an ignored path is not protection for an already
  tracked file. Keep intentional runtime fixtures synthetic and minimal.
- Never use real personal phone numbers, identity documents, private email
  addresses or credentials as fixtures. Preserve intentional public project
  attribution and Git author identity; do not silently rewrite them.
- Before every commit and push, inspect the complete staged diff and any new
  files for personal paths, private data and runtime artifacts. Run the shared
  secret-scanning hook; also review privacy manually, since Gitleaks does not
  establish that personal information is absent. Stop on uncertain findings
  until they are verified as synthetic or explicitly approved for publication.
- If private data has entered history, stop publishing it and report the scope
  without repeating sensitive values. Deleting the latest copy is insufficient.
  History rewriting and force-pushing require explicit owner authorization,
  a local backup, narrowly scoped replacements, verification and an exact
  old-ref lease. Never merge or push old history back into cleaned history.
  Disclose remaining PR refs, caches, forks and backups; never claim complete
  erasure from a branch-only cleanup. Restore temporary protections afterward.

## Local verification

- There is no CI gate. Before committing Rust changes run `cargo fmt --all`
  and focused tests, e.g. `cargo test -p otto --lib approval` or
  `cargo test -p otto-cli --test tui_pty`. A whole crate runs with
  `cargo test -p otto-server`; the native workspace suite is
  `cargo test --workspace`. Tests are offline by default; no live provider or
  real credentials. PTY tests use controlled test terminals.
- `cargo build -p otto-cli` builds the debug executable; `make build` builds
  release and copies it to `./otto`. `make run` launches that binary using
  `otto.env`, so build first. `make install` also builds the Go connector and
  installs bundled skills.
- `make check-fast` selects checks for paths changed since `origin/main` (or
  `main`), including untracked files; `make test-tui` runs both PTY targets.
  `make connect-check` builds the test binary and runs Go vet/race tests.
  Run full `make check` or `make check-linux` only when asked. The full gate
  does not build a release binary or browser frontend. See [local verification](docs/development/workflow.md#local-verification).
- Documentation-only edits need no new tests: check links, paths, examples and
  Markdown. Include commands, results and failures in the PR body; after
  verification, open the PR without another blanket confirmation.
- Install the shared pre-commit hook once per clone with `make setup-git-hooks`
  (requires Gitleaks and Node). It scans staged secrets and enforces code
  limits. Code files (`.rs`, `.go`, `.js`, `.mjs`, `.py`, `.sh`) are limited to
  800 lines and 200 characters per line. `make code-limits` also rejects generic
  names (`utils`, `util`, `helpers`, `helper`, `common`, `misc`, `types`, `config`)
  and requires Rust test-only files under `crates/*/src` to have `tests` or
  `<domain>_tests` in their path (and vice versa).
- Full sandbox acceptance requires macOS 26+ with standalone Command Line
  Tools; Linux tests do not validate Seatbelt. The pinned Rust toolchain is in
  `rust-toolchain.toml`.
