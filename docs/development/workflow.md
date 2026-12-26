# Development workflow

[Development guide](../development.md) · [Testing](testing.md) · [Contracts](contracts.md)

## Development isolation and ownership

Use a development branch for features and fixes. You can use the current
checkout or a separate worktree.

```bash
git switch -c feat/my-change
```

Track multi-step work in a local plan with the problem, dated user decisions,
completed and remaining work, limitations and agreed follow-ups.
Delegation needs bounded file ownership. Preserve other workers' changes.
When a design/spec is needed, obtain explicit approval before production code
or tests, then complete the agreed scope without repeated confirmation.

## Rust workflow

Use the toolchain pinned in
[`rust-toolchain.toml`](../../rust-toolchain.toml). Workspace dependencies are exact-pinned in
`Cargo.toml`. Keep platform-specific code behind `cfg`.

Full sandbox acceptance requires macOS 26+ and standalone Command Line Tools
selected at `/Library/Developer/CommandLineTools`. Linux builds/runs without a
sandbox and cannot establish Seatbelt behavior.

Seatbelt-backed tests print `SKIP` and pass when `/usr/bin/sandbox-exec` is
absent or cannot run, as in a nested sandbox. Before merging a sandbox change,
run `make sandbox-acceptance` on macOS 26+ outside any sandbox. It sets
`OTTO_REQUIRE_SEATBELT=1`, which makes every such skip a panic carrying the
skip reason, and runs only the sandbox tests (all of `otto-sandbox`, and in `otto-assembly`
`sandbox_runtime::` and `sandbox_switch::`, and in `otto-shell-tool` `bash::`, and the `otto-cli` Seatbelt
workspace-load test).

Canonical targets (see root `Makefile`):

| Command | Purpose |
| --- | --- |
| `make build` | Release binary copied to `./otto` |
| `make install` | Build/install Otto, otto-connect and bundled skills |
| `make rust-fmt` | `cargo fmt --all -- --check` |
| `make rust-lint` | Workspace/all-targets Clippy with warnings denied |
| `make rust-test` | Workspace native tests, including PTY tests |
| `make sandbox-acceptance` | Sandbox tests with `OTTO_REQUIRE_SEATBELT=1`: skips fail; macOS 26+, outside any sandbox |
| `make test-tui` | Only `tui_pty` and `tui_attach_pty` |
| `make connect-check` | Build test runtime; Go formatting, vet and race tests (needs Go 1.27.5, see below) |
| `make scripts-test` | Offline Node tests beside scripts |
| `make license-check` | Rust non-dev dependency license policy |
| `make code-limits` | File length, line length and file-name limits |
| `make check` | macOS: code limits, formatting, lint (including `lint-encrypted-sessions`) and `check-tests` |
| `make check-tests` | Native, encrypted-session, connector, script and keychain-acceptance tests; diff whitespace check |
| `make check-linux` | Code limits, formatting, lint, native, encrypted-session, connector, script and keychain-acceptance tests, license check, diff whitespace check |
| `make check-fast` | Manual path-selected checks since merge-base with `origin/main` |
| `make mutants-diff` | Report-only mutation check of the Rust lines changed since `main`; see [Mutation check](#mutation-check) |
| `make lint-encrypted-sessions test-encrypted-sessions` | Lint and test `otto-session` with the opt-in draft enabled, including integration tests |
| `make test-keychain-acceptance` | Run the offline Python checks; on macOS also run the Swift state tests and compile the acceptance app (no signing or UI launch) |

The gates do not build a release binary. `connect-check`
resolves the test binary under `CARGO_TARGET_DIR` when set (relative paths are
resolved from the checkout), otherwise under `target/`. Keep the host test
`TMPDIR` outside every admitted Git checkout/worktree: Seatbelt rejects private
state nested under a writable worktree root.

Keep Cargo feature sets aligned across targets: `connect-check` uses `cargo test --workspace
--no-run` to reuse the native test build, not a separate `cargo build` feature
set. Default tests remain offline; live provider probes are opt-in.

The chat connector requires Go 1.27.5 (`chat-connector/go.mod`). When the `go`
on `PATH` is older and `GOTOOLCHAIN=local`, Go refuses to build the module.
Pass the toolchain explicitly, for example
`make connect-check GO=$HOME/sdk/go1.27.5/bin/go`. `connect-check` and
`connect-build` use `$(GO)` for `go vet`, `go test`, `go build` and for the
`gofmt` in the same `GOROOT`.

### Dependency licenses

`scripts/license-check.mjs` reads the locked non-dev Rust dependency graph,
including optional/target-specific crates resolved by Cargo. `OR` needs one
allowed alternative; `AND` needs all. `ALLOWED` is the canonical allowlist.
Review a package's license before extending it. Missing metadata requires a
reviewed `name@version` entry in `CLARIFIED`, so upgrades get reviewed again.
Dev-only Rust and the Go module are outside this metadata check. Cargo may
need network access to fetch missing crates. Binary distribution also requires
review of applicable third-party notice obligations.

### Outbound-network capability release gate

Before releasing any new capability that can make network requests outside the
existing sandboxed shell boundary, require an explicit authority declaration in
the approved spec/release record: identify the capability and owner, its
permitted destinations (including redirect/DNS behavior), credential handling,
user consent/approval model, and the tests that establish its boundary. A
missing or ambiguous declaration blocks release; do not infer authority from
sandbox settings that do not govern the capability.

Run `make outbound-network-acceptance` as the offline P2 release gate. It runs
shared destination and filtered proxy tests, all `otto-web-tools` tests,
provider and MCP service boundary tests, assembly
network modes, controller tool-definition parity, sandbox IP-only/closed-policy
tests and controller sandbox amendment tests. The gate uses no live providers, external services or
credentials. Confirm test discovery if test names or crate layout change.

### Local verification

The repository has no CI; no gate runs automatically on a PR. Run full
`make check`/`make check-linux` only when asked. Before committing Rust changes,
run `cargo fmt --all` and tests covering the changed behavior, for example:

```bash
cargo test -p otto-controller --test storage_boundary
cargo test -p otto-approval
cargo test -p otto-fs
cargo test -p otto-storage --lib
cargo test -p otto-faults --lib
cargo test -p otto-session
cargo test -p otto-tui --lib tui::
cargo test -p otto-cli --test tui_pty --test tui_attach_pty
```

Build the binary with `cargo build -p otto-cli` (or `cargo build`). Tests of
the lower and frontend crates run per crate: `cargo test -p otto-fs`, `cargo test -p otto-process`, `cargo test -p otto-random`, `cargo test -p otto-http-transport`, `cargo test -p otto-log`, `cargo test -p otto-herdr`, `cargo test -p otto-storage`, `cargo test -p otto-faults`, `cargo test -p otto-session`,
`cargo test -p otto-http-client`,
`cargo test -p otto-http-server`,
`cargo test -p otto-acp`, `cargo test -p otto-tui`, and `cargo test -p otto-cli --test <name>` for a file
in `crates/cli/tests/`. `cargo test -p otto-cli --test crate_dependencies` checks the crate dependency direction (see [code organization](../code-organization.md#crate-dependency-direction-test)). The first `cargo test -p <crate>` after a
`--workspace` build compiles a second set of dependency artifacts, because
`-p` unifies Cargo features over fewer packages; both sets stay cached in
`target/`. `make check-fast` therefore selects tests with `--workspace --lib
-- <module>::` and `--workspace --test <name>`.

Docs-only changes need no new tests: check links, paths, examples and Markdown.
Report each verification command, result and cause of failure in the PR body;
do not hide failing gates or weaken checks. Use focused imperative commits.
After implementation and verification, open the PR without another blanket
confirmation; opening it ends the task.

### Mutation check

`make mutants-diff` runs [cargo-mutants](https://mutants.rs/) 27.1.0 on the
lines of `crates/**/*.rs` that the branch changed since its merge base with
`main` (`MUTANTS_BASE` selects another base). cargo-mutants changes one
expression at a time, for example `>` to `>=` or a function body to
`Default::default()`, and runs the package's tests. A mutant is *missed* when
every test still passes. Install the tool with
`cargo install --locked cargo-mutants --version 27.1.0`.

The script runs one `cargo mutants --in-diff` per changed package with
`--all-features`, 2 parallel jobs, `nice -n 10`, `CARGO_BUILD_JOBS=2` and
`RUST_TEST_THREADS=8`. It writes a Markdown report to
`target/mutants-diff/report.md` and prints it. Paste the report into the PR
body. The check only reports: the exit status is 0 whatever the outcomes, and
the reviewer judges each missed mutant as either a missing test or a change
with no observable effect (an equivalent mutant). There is no exemption list.

Some packages skip slow tests that would run once per mutant; the report names
them. `otto-controller` skips the two `markdown_memory_plugin` tests in
`crates/controller/tests/memory_plugin_source.rs` (about 20 s each), so a
mutant only they catch shows as missed. The list is `skipped_tests` in
`scripts/mutants-diff.sh`.

### Code limits

[The code-limits checker](../../scripts/code-limits.mjs) enforces size and
file-name rules on code files (`.rs`, `.go`,
`.js`, `.mjs`, `.py`, `.sh`): at most 800 lines per file, at most 200 Unicode
code points per line, and no file or Rust module named `utils`, `util`,
`helpers`, `helper`, `common`, `misc`, `types` or `config`. A Rust `mod.rs`
counts under its directory name and a Go `_test` suffix is ignored.
`GENERIC_NAME_EXCEPTIONS` is empty. No baseline exempts a file from the
size limits.

A Rust file under `crates/**/src` is test-only when its `mod name;`
declaration, or an ancestor module's, carries a `cfg` that requires `test`,
such as `#[cfg(test)]` or `#[cfg(all(test, unix))]` but not
`#[cfg(any(test, feature = "..."))]`. The check walks the module tree from
`lib.rs` and `main.rs` of each crate and resolves `#[path]`. A test-only file needs a
directory or file stem named `tests` or ending in `_tests` in its path, and a
file with such a name must be test-only. Inline `#[cfg(test)] mod name { ... }`
blocks are not files and are not checked.

The pre-commit hook checks staged content (`--staged`); the test-module rule
reads every crate source from the index, because a staged parent module can
change how an unstaged child is compiled. `make code-limits`,
`make check`, `make check-linux` and `make check-fast` check every tracked or
untracked, not ignored, code file in the worktree.

### ACP integration-test navigation

`crates/cli/tests/acp_stdio.rs` and `acp_attach.rs` own the process/JSON-RPC
harnesses. Scenario modules under their matching directories cover protocol,
approvals, commands, tasks and relay behavior. Add cases to the owning
scenario module rather than duplicating harnesses.

## Secret scanning

Install Gitleaks (`brew install gitleaks` on macOS) and Node.js, then run
`make setup-git-hooks` once per clone. The shared worktree pre-commit hook scans
staged changes with Gitleaks and then applies the [code limits](#code-limits)
to them; it fails on findings, violations or scanner errors, and refuses to
overwrite a different hook. A hook installed before the code limits differs
from `scripts/pre-commit`: delete `$(git rev-parse --git-path hooks)/pre-commit`
and run `make setup-git-hooks` again. There is no CI history scan. For a manual scan:

```bash
gitleaks git -v --redact --ignore-gitleaks-allow
```

Inline allow comments do not bypass scanning. `.gitleaksignore` contains only
reviewed historical false-positive fingerprints with reasons; never exclude
whole directories, rules or commits. Review scanner/ignore changes as security
changes. Hooks can be bypassed: keep real secrets out of tracked files and
revoke/rotate any exposed credential immediately; later deletion is insufficient.

## Changelog

[CHANGELOG.md](../../CHANGELOG.md) shows the current week's pending changes and
links to the [weekly archive](../../CHANGELOG.md#weekly-archive) and release notes.
Weeks start on Monday. Git and release tags retain the full history.

- Add concise pending entries under `Unreleased` for observable features,
  fixes, security, compatibility, performance or development/setup changes.
  Internal refactors, typo fixes and changelog maintenance need no entry.
- When adding an entry in a new week, move the prior week's entries to
  `docs/changelog/YYYY-MM-DD.md` using the Monday date, link that page under
  `Weekly archive`, and add the new week under `Unreleased`.
- Group related changes into one resulting outcome; remove superseded claims
  instead of accumulating intermediate behavior. Use categories only when useful;
  omit empty categories and avoid repeating one impact under several headings.
- Put changed defaults, breaking changes, required user action and migration or
  downgrade warnings first. Keep actionable compatibility guidance while it
  still matters; link current manuals instead of copying configuration/protocols.
- Link a PR (or commit) where useful. Do not copy commit lists, add a per-PR
  ledger or claim unmeasured speedups.
- Keep release summaries brief. Older entries may be condensed when superseded.
  Retain still-relevant compatibility guidance.
- In a release PR, summarize the weekly entries since the previous release under
  `## X.Y.Z - YYYY-MM-DD` in [release notes](../changelog/releases.md), newest first.
  Add the matching heading and link in the root changelog. Archive any entries
  still under `Unreleased` on their weekly page. Use the intended release date.
  `make bump` changes version files only.

## Releases

`[workspace.package] version` in `Cargo.toml` is shared by every workspace crate
(`version.workspace = true`). The `Cargo.lock` entries of the crates that
`scripts/release.mjs` rewrites must match it (covered by
`crates/cli/tests/version.rs`).
Version changes belong **only in release PRs** via `make bump VERSION=X.Y.Z`,
never feature/fix PRs. Versioning is patch-only in 0.x, even for incompatible
changes; 1.0.0 is a maintainer decision.

1. On a branch, run `make bump VERSION=X.Y.Z`. `scripts/release.mjs` requires
   a plain greater version, rewrites exact manifest/lockfile locations without
   network access, and rejects missing or ambiguous matches.
2. Update the [changelog](#changelog), commit, open a PR titled `Release vX.Y.Z`,
   and merge.
3. On up-to-date `main`, run `make release-tag`. It requires HEAD equal to
   `origin/main`, a clean tree and an absent local/remote tag; it creates and
   pushes annotated `vX.Y.Z`, then runs `gh release create` (requires `gh`).

GitHub-generated release notes summarize merged PRs; review them alongside the
curated changelog, especially migration instructions.

### Build metadata

`crates/assembly/build.rs` embeds the 12-character commit plus `.dirty` for tracked
changes when the build script runs. Without Git it falls back to `OTTO_GIT_HASH`,
then `unknown`. `otto_assembly::VERSION` is shown by `--version`, ACP agent info and MCP
client info. Build metadata is not a release version bump.
