# `otto-cli` contributor guide

`otto-cli` composes the workspace into the `otto` executable. It owns process startup, command-line parsing and dispatch, command-specific orchestration, and shutdown; it is the top-level binary boundary, not the home for runtime, HTTP, ACP, or terminal-front-end behavior. The binary is `src/main.rs`; the library's composition root is `otto_cli::run` in `src/run.rs`.

## Boundaries

This crate is the last workspace dependency layer. It composes `otto`, `otto-core`, `otto-platform`, `otto-session`, `otto-storage`, `otto-server`, `otto-client`, `otto-terminal`, and `otto-acp`. Keep domain behavior in `otto`, HTTP routes in `otto-server`, ACP in `otto-acp`, and the TUI, REPL, and login flows in `otto-terminal`; command modules should call those owners rather than duplicate their behavior. `otto-eval` is an optional dependency behind the off-by-default `eval` feature. Without it, `otto eval` reports the unavailable feature and exits 2; its implementation belongs in [otto-eval](../otto-eval/README.md).

## Source map and reading path

- [`src/main.rs`](src/main.rs) binds real process arguments, environment, signals, and Tokio runtime to the testable library entry point.
- [`src/lib.rs`](src/lib.rs) exposes the CLI library modules.
- [`src/flags.rs`](src/flags.rs) parses ordinary CLI flags; [`src/run.rs`](src/run.rs) composes startup, dispatch, and exit status.
- [`src/run/`](src/run/) contains lifecycle and dispatch details such as attach, eval feature gating, process handling, session setup, and subcommands.
- Command modules at [`src/`](src/) include setup, config, storage, workflow, plugin, memory, serve, and ACP orchestration.
- [`tests/`](tests/) exercises the executable boundary, including binary, serve, ACP, signals, PTY, version, and plugin behavior; unit tests also live beside implementation modules.

A useful trace is `main` → `run` → flag/command dispatch → the owning crate's API → exit/diagnostic handling. For `otto eval`, trace [`src/run/eval_gate.rs`](src/run/eval_gate.rs) into the feature-gated `otto-eval` crate. Integration tests can be run individually with `cargo test -p otto-cli --test <name>`.

`otto memory recall-trial` takes no arguments and runs before the runtime starts.
It reads only user and managed configuration and evaluates the existing built-in
memory store, without initializing or modifying it. It prints anonymized
JSON aggregates for stored workspace scopes; it does not check which current
directories map to those scopes. Disabled memory, plugin backends, invalid
configuration, and unavailable stores produce a short diagnostic instead.

With the default `env-encrypted-transcripts` feature, `main.rs` removes
`OTTO_TRANSCRIPT_KEY` from the process environment before any thread starts and
passes the passphrase to `run_process`. After the workspace identity exists,
`src/run/encrypted.rs` moves it into an `otto_session::PassphraseSessionRepository`
and installs that repository as the process `Storage` session repository, so
startup, `--continue`, `--prompt`, `--archive`, `otto delete` and the in-session
`/new`, `/resume`, `/fork`, `/archive`, `/delete`, sub-agent transcripts and
workflow step transcripts read and write `.jsonl.ottoenc` files. The repository keeps the passphrase and the
keys derived from it in zeroized buffers until the process exits; it has no `Debug` output or accessor for it, and child processes
do not inherit the variable because it was removed first. `serve`, ACP, remote
attach and other subcommands are rejected with the variable set. Without the feature
the binary rejects the variable, so a requested encrypted session never writes
plaintext. Do not put the value in CLI arguments or config files.

## Verification

Run `cargo test -p otto-cli` for this crate, or focus a boundary test such as `cargo test -p otto-cli --test binary_e2e`. Build with `cargo build -p otto-cli`. To verify the optional evaluation path use `cargo test -p otto-cli --features eval` and the eval crate's focused instructions. PTY coverage is in `tests/tui_pty.rs` and `tests/tui_attach_pty.rs`; the repository also provides `make test-tui`.

When changing CLI behavior, update this guide and any affected canonical docs, schemas, tests, or command descriptions in the same PR. Keep binary-facing behavior and feature defaults aligned with the manifest and tests.
