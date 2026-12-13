# `otto-cli` contributor guide

`otto-cli` composes the workspace into the `otto` executable. It owns process startup, command-line parsing and dispatch, command-specific orchestration and shutdown. It is the top-level binary boundary, not the home for runtime, HTTP, ACP or terminal interface behavior. The binary is `src/main.rs`, the library's composition root is `otto_cli::run` in `src/run.rs`, and the terminal user interface (full-screen TUI, line REPL, login flows, REPL slash commands) is in the [`otto-tui`](../tui/README.md) crate, which this crate calls.

## Boundaries

This crate is the last workspace dependency layer. It composes `otto-assembly`, `otto-controller`, `otto-core`, `otto-transcript`, `otto-config`, `otto-config-store`, `otto-fs`, `otto-process`, `otto-log`, `otto-herdr`, `otto-session`, `otto-storage`, `otto-tui`, `otto-http-server` and `otto-acp` (the full list is in `Cargo.toml`). Keep domain behavior in `otto-assembly` and `otto-controller`, HTTP routes in `otto-http-server`, the HTTP client in `otto-http-client`, ACP in `otto-acp` and the terminal interface in `otto-tui`. Command modules call those owners rather than duplicate their behavior. `otto-tui` must not depend on this crate.

## Source map and reading path

- [`src/main.rs`](src/main.rs) binds real process arguments, environment, signals, and Tokio runtime to the testable library entry point.
- [`src/lib.rs`](src/lib.rs) exposes the library modules.
- [`src/flags.rs`](src/flags.rs) parses ordinary CLI flags; [`src/run.rs`](src/run.rs) composes startup, dispatch, and exit status.
- [`src/run/`](src/run/) contains lifecycle and dispatch details such as attach, process handling, session setup, and subcommands.
- Command modules at [`src/`](src/) include setup, config, storage, plugin, serve, and ACP orchestration.
- [`tests/`](tests/) exercises the executable boundary, including binary, serve, ACP, signals, PTY, version, and plugin behavior. [`tests/tui_pty.rs`](tests/tui_pty.rs) and [`tests/tui_attach_pty.rs`](tests/tui_attach_pty.rs) drive the `otto` binary on a pseudo-terminal and cover real terminal interaction. Unit tests also live beside implementation modules.

For process-level behavior, a useful trace is `main` → `run` → flag/command dispatch → the owning crate's API → exit/diagnostic handling. Integration tests can be run individually with `cargo test -p otto-cli --test <name>`.

With the default `env-encrypted-transcripts` feature, `main.rs` removes
`OTTO_TRANSCRIPT_KEY` from the process environment before any thread starts and
passes the passphrase to `run_process`. After the workspace identity exists,
`src/run/encrypted.rs` moves it into an `otto_session::PassphraseSessionRepository`
and installs that repository as the process `Storage` session repository.
These paths then read and write `.jsonl.ottoenc` files: startup, `--continue`,
`--prompt`, `--archive`, `otto delete`, the in-session `/new`, `/resume`,
`/fork`, `/archive` and `/delete`, and the sub-agent transcripts. The repository
keeps the passphrase and the keys derived from it in zeroized buffers until the
process exits. It has no `Debug` output or accessor for the passphrase. Child
processes do not inherit the variable, because it was removed first. `serve`,
ACP, remote attach and other subcommands are rejected with the variable set.
Without the feature the binary rejects the variable, so a requested encrypted
session never writes plaintext. Do not put the value in CLI arguments or config files.

## Verification

Run `cargo test -p otto-cli` for this crate, or focus a test target such as `cargo test -p otto-cli --test binary_e2e`. Build with `cargo build -p otto-cli`. Real-terminal coverage is `cargo test -p otto-cli --test tui_pty` and `cargo test -p otto-cli --test tui_attach_pty`, or `make test-tui` for both. The terminal interface's unit tests and its dependency boundary test are in `otto-tui` (`cargo test -p otto-tui`).

When changing CLI behavior, update this guide and any affected canonical docs, schemas, tests, or command descriptions in the same PR. Keep binary-facing behavior and feature defaults aligned with the manifest and tests.
