# `otto-sandbox`

`otto-sandbox` restricts what tools and child processes can access: Seatbelt process isolation, environment filtering, and the confined workspace file-access boundary. It owns no model, session, provider or configuration-file logic.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the `Driver` and `CommandExecutor` traits, `Executor` (validates each `Request` against a `Policy` and the driver's `Capabilities` before the driver sees it), `Error`, `UnavailableReason`, `WriteScope` and `PrivateDirectories`.
- [`src/seatbelt.rs`](src/seatbelt.rs) and `src/seatbelt/`: the macOS driver (`SeatbeltDriver`), profile generation from `testdata/sandbox/profile_v1.sb`, the self-test, the private state directories and the violation log reader. The module exists only on macOS.
- [`src/direct.rs`](src/direct.rs): the unconfined driver for an explicit `--sandbox off`.
- [`src/process.rs`](src/process.rs): child processes in their own process group, with cancellation and grace-period kill. Children register with `otto_process::child_fence`.
- [`src/environment.rs`](src/environment.rs): classifies host environment variables for a child (withheld, passed, or redacted from transcripts); [`src/urlprivacy.rs`](src/urlprivacy.rs) extracts URL userinfo for that classification.
- [`src/read_denylist.rs`](src/read_denylist.rs), [`src/write_scope.rs`](src/write_scope.rs), [`src/worktrees.rs`](src/worktrees.rs): the read denylist, the write scopes, and discovery of admitted Git worktrees.
- [`src/git.rs`](src/git.rs): bounded read-only `git` runs through an executor.
- [`src/info.rs`](src/info.rs) and [`src/control.rs`](src/control.rs): `SandboxInfo` (status shown by frontends and the system prompt) and the `SandboxControl` reload capability.
- [`src/workspace.rs`](src/workspace.rs): `workspace::confined::Workspace` (pinned root, no-follow path resolution used by every file tool) and `workspace::git_read_only` (write refusal for `.git` and `.otto` identity files).

## Boundaries

- Workspace identity and admission stay in `otto-session` (`otto_session::workspace`). `workspace::git_read_only` reads `otto_session::workspace::READ_ONLY_PATHS`, so this crate depends on `otto-session` and sits above it.
- Editing the `[sandbox]` table of the configuration file is not enforcement and is in `otto-config-store` (`sandbox_edit`), because it uses the configuration file writer.
- The wiring that builds an executor from resolved configuration (`runtime::sandbox_runtime`, `runtime::sandbox_switch`) is in `otto-application`.
- Dependencies: `otto-core`, `otto-fs`, `otto-process`, `otto-session`, and external crates (`nix`, `tokio`, `tokio-util`, `serde`, `serde_json`, `thiserror`, `async-trait`). Dependents: `otto-config-store`, `otto-application`, `otto-http-client`, `otto-http-server`, `otto-acp`, `otto-app`.
- The `test-support` feature exposes `seatbelt::driver::skip_seatbelt_test`, `unavailable_reason` and the `control::FakeSandbox` double to dependent crates' tests. It is off in shipped builds.

## Trace a change

For a rule that decides what a bash command can read or write, start at `read_denylist.rs` or `write_scope.rs`, then follow it into `seatbelt/profile/`. For a file tool that escapes the workspace, start at `workspace/confined.rs`. For an environment variable that reaches a child, start at `environment.rs`.

## Verification

Run `cargo test -p otto-sandbox`. The Seatbelt tests require macOS and must run outside any sandbox; set `OTTO_REQUIRE_SEATBELT=1` (as `make sandbox-acceptance` does) to make a skipped Seatbelt test fail. Follow [local verification](../../../docs/development/workflow.md#local-verification) for the wider checks.
