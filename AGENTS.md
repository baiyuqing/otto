# Repository rules

Read this file and every `AGENTS.md` along the path you change before operating. Scoped rules add to these. For new work, follow the [contributor quickstart](docs/development/quickstart.md): confirm isolation, route ownership before broad searches or edits, trace contracts, and select focused verification. Use [code organization](docs/code-organization.md) for ownership and [development guides](docs/development.md) for contracts and workflow.

## Required routing and boundaries

- Every Cargo crate under `crates/` must have a `README.md` describing responsibility, boundaries, entry points, source layout and verification. Add one with a new crate.
- When a change makes a guide inaccurate, update it in the same change; ownership transfers update both affected guides and [the ownership map](docs/code-organization.md). Internal edits that leave guidance accurate need no README-only churn.
- Follow crate ownership and dependency direction in the ownership map. Browser client `otto-plus` is separate; `chat-connector/` is an independent Go ACP client. Supported providers are only `claude`, `openai-compatible` and `chatgpt`.

## Safety and release constraints

- Features/fixes belong in a dedicated `.worktree/<name>` under the primary checkout, never on `main`. Track multi-step work in ignored `.worktree/<name>.plan.md` with decisions, progress and limitations. Obtain explicit design approval when a design/spec is needed before code or tests.
- Keep session history append-only and compatible. Use shared pinned filesystem operations for workspace/skill paths. Native Bash runs through `sandbox`; only explicit `off` is unsandboxed. Follow [implementation contracts](docs/development/contracts.md#agent-implementation-contracts).
- Changes to model-callable capabilities update short input/output descriptions and affected code, schemas, tests and canonical docs together; notable impacts go under `Unreleased`. See [capability descriptions](docs/development/contracts.md#capability-descriptions) and [changelog rules](docs/development/workflow.md#changelog).
- Version files change only in release PRs via `make bump VERSION=X.Y.Z`. Ship requested features enabled by default unless required user input is absent. The developer-only `otto-session/draft-encrypted-sessions` remains out of default builds until format review, signed-Mac authorization, and review of persistence/forwarding sites are complete; test it explicitly and revisit for user-facing rollout.
- Keep API keys and chat secrets in environment variables, never tracked files or logs; ChatGPT credentials come from `otto login`.
- Every commit requires the committer's `Signed-off-by: Name <email>` trailer; use `git commit -s` and verify it. For owner commits use Yuqing Bai and the owner's explicitly configured canonical email as author and committer; never guess or use tool identities. Others retain and sign off with their own identities. Never fabricate historical sign-offs; identity rewrites require explicit owner authorization and preserve unrelated identities.
- Before every commit/push, inspect the full staged diff and new files for private paths/data and runtime artifacts, run the shared secret-scanning hook, and review privacy manually. Never commit machine-specific absolute paths/private directory names, local workspace identity/state, transcripts, credentials, privacy-audit exports, history-cleanup backups, or real personal data as fixtures. Use repository-relative paths, `$HOME`, `<workspace>` or fictitious paths. If private data entered history, stop publishing and report scope without repeating it. History rewrites/force-push require explicit owner authorization, backup, narrow replacements, verification and exact old-ref lease; never merge/push old history back into cleaned history. Disclose remaining refs/caches/forks/backups; do not claim complete erasure from branch-only cleanup; restore protections.

## Verification

There is no CI gate. Before committing Rust changes run `cargo fmt --all` and focused tests. Tests are offline by default; use no live providers or real credentials. Documentation-only changes need link/path/example/Markdown checks. See [local verification](docs/development/workflow.md#local-verification) for commands, limits, hooks and platform caveats. Run full `make check`/`make check-linux` only when asked. After verification, open the PR without another blanket confirmation.
