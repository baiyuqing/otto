# `otto-app` contributor guide

`otto-app` composes the workspace into the `otto` executable. It owns process startup, command-line parsing and dispatch, command-specific orchestration, shutdown, and the terminal frontend in `otto_app::terminal` (full-screen TUI, line REPL, login flows, REPL slash commands). It is the top-level binary boundary, not the home for runtime, HTTP, or ACP behavior. The binary is `src/main.rs`, the library's composition root is `otto_app::run` in `src/run.rs`, and the terminal frontend presents and routes user interaction while shared runtime and domain behavior stays in `otto-runtime`.

## Boundaries

This crate is the last workspace dependency layer. It composes `otto-runtime`, `otto-core`, `otto-platform`, `otto-session`, `otto-storage`, `otto-http-server`, `otto-http-client`, and `otto-acp`. Keep domain behavior in `otto-runtime`, HTTP routes in `otto-http-server`, the HTTP client in `otto-http-client`, and ACP in `otto-acp`. Command modules and the terminal frontend call those owners rather than duplicate their behavior. Terminal attach mode (`--attach`) goes through `otto-http-client`. Keep internal TUI dependencies flowing through the interaction kernel, feature presenters, and rendering layers as checked by [`tests/tui_boundary.rs`](tests/tui_boundary.rs). `otto-eval` is an optional dependency behind the off-by-default `eval` feature. Without it, `otto eval` reports the unavailable feature and exits 2; its implementation belongs in [otto-eval](../otto-eval/README.md).

## Source map and reading path

- [`src/main.rs`](src/main.rs) binds real process arguments, environment, signals, and Tokio runtime to the testable library entry point.
- [`src/lib.rs`](src/lib.rs) exposes the library modules, including `terminal`.
- [`src/flags.rs`](src/flags.rs) parses ordinary CLI flags; [`src/run.rs`](src/run.rs) composes startup, dispatch, and exit status.
- [`src/run/`](src/run/) contains lifecycle and dispatch details such as attach, eval feature gating, process handling, session setup, and subcommands.
- Command modules at [`src/`](src/) include setup, config, storage, workflow, plugin, memory, serve, and ACP orchestration.
- [`tests/`](tests/) exercises the executable boundary, including binary, serve, ACP, signals, PTY, version, and plugin behavior. [`tests/tui_pty.rs`](tests/tui_pty.rs) and [`tests/tui_attach_pty.rs`](tests/tui_attach_pty.rs) cover real terminal interaction. Unit tests also live beside implementation modules.

### Terminal frontend

- [`src/terminal.rs`](src/terminal.rs) declares the `cli`, `program_resume`, and `tui` modules. The public entry points are `terminal::tui::run_with_observer_bindings`, `terminal::tui::attach`, `terminal::cli::repl`, and `terminal::cli::login`.
- [`src/terminal/cli/`](src/terminal/cli/) contains login, REPL, and REPL commands. Start at [`src/terminal/cli/repl.rs`](src/terminal/cli/repl.rs), then follow prompt/render/command modules and [`src/terminal/cli/repl_commands.rs`](src/terminal/cli/repl_commands.rs). [`src/terminal/cli/wordmark.rs`](src/terminal/cli/wordmark.rs) holds the four `otto` wordmark rows shared by the REPL banner and the TUI start screen ([`src/terminal/tui/render/startup_logo.rs`](src/terminal/tui/render/startup_logo.rs)).
- [`src/terminal/tui/mod.rs`](src/terminal/tui/mod.rs) owns the full-screen event and terminal lifecycle. [`src/terminal/tui/app.rs`](src/terminal/tui/app.rs) handles interaction state, including the phases of a queued input in [`src/terminal/tui/app/pinned_input.rs`](src/terminal/tui/app/pinned_input.rs). [`src/terminal/tui/backend.rs`](src/terminal/tui/backend.rs) selects local or attached behavior. [`src/terminal/tui/features/`](src/terminal/tui/features/) contains feature presenters. [`src/terminal/tui/render.rs`](src/terminal/tui/render.rs) lays out each frame and draws the Chat screen through the ratatui widgets in [`src/terminal/tui/render/`](src/terminal/tui/render/) (transcript, composer, pinned queued inputs above the composer, suggestions, task panel, footer). Each widget holds the values it reads as fields, and a `StatefulWidget` returns what the renderer computes (caret position, transcript scroll bounds). [`src/terminal/tui/transcript.rs`](src/terminal/tui/transcript.rs) formats transcript rows. [`src/terminal/tui/transcript/tool_content.rs`](src/terminal/tui/transcript/tool_content.rs) and [`diff_rows.rs`](src/terminal/tui/transcript/diff_rows.rs) build the default view of a tool call (header argument, capped result rows, numbered diff), and [`blocks.rs`](src/terminal/tui/transcript/blocks.rs) decides which entries produce rows and where blank separators go, for both the renderer and the render cache.
- [`src/terminal/tui/attach.rs`](src/terminal/tui/attach.rs) and [`src/terminal/tui/attach/`](src/terminal/tui/attach/) implement attached transport and event handling.

For a user action in the terminal, trace terminal input → interaction/app state → backend or `otto-runtime` controller → events/state → presenter/rendering. For attach mode, follow the backend into the attach transport and then back into the same UI interaction/render path.

For process-level behavior, a useful trace is `main` → `run` → flag/command dispatch → the owning crate's API → exit/diagnostic handling. For `otto eval`, trace [`src/run/eval_gate.rs`](src/run/eval_gate.rs) into the feature-gated `otto-eval` crate. Integration tests can be run individually with `cargo test -p otto-app --test <name>`.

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

## Workspace memory

In the local TUI, `/memory workspace` opens project inventory and its comparison
with the most recent sent request for this session. Press `v` to switch views,
`n` for the next inventory page, `r` to refresh, or `c` to inspect repository
instructions via `/context`. Select a project record and press Enter to verify
and reveal its current revision. In the sent-request view, `q` reveals the
recall input when available; that input does not prove keyword matching.
Escape closes a disclosure. The command is read-only and unavailable in
attach mode and the line REPL. Recent send evidence is not restored on restart.

## Session Inspector

F5 opens/closes the read-only Session Inspector from Chat without touching the
composer draft or images. Tab and Shift+Tab switch Context/Timeline; arrows
select, Enter expands a section or opens a scrollable detail document, and Esc
returns. F5 also closes nested inspector details, but never covers an existing
modal or observer. `/help` includes these bindings; `/context` remains unchanged.

[`features/inspector.rs`](src/terminal/tui/features/inspector.rs) reuses the Context
presenter's report, basis, search, order and excluded-item behavior. Its segmented
bar shows selected-basis section estimates, not provider usage or capacity.
[`render/inspector_view.rs`](src/terminal/tui/render/inspector_view.rs) adds foreground-only
selection, tabs, and a split detail preview at 100 inner columns; narrower views
use Enter drilldown. Timeline is rebuilt from the current TUI transcript, grouping
entries by user turn and showing tools/results; it is not a historical provider
request archive. Folded tool results are adjacent to their call, not independently
timestamped events. Reopen to fetch a fresh Context report; Timeline updates live.
No new runtime configuration, dependencies, persistence format or backend API.

## Verification

Run `cargo test -p otto-app` for this crate, or focus a test target such as `cargo test -p otto-app --test binary_e2e`. For the terminal frontend, run `cargo test -p otto-app --lib` for the unit tests, `cargo test -p otto-app --test tui_boundary` for the dependency boundary, and use the focused test module nearest a changed interaction, presenter, or renderer before broader verification. Build with `cargo build -p otto-app`. To verify the optional evaluation path use `cargo test -p otto-app --features eval` and the eval crate's focused instructions. Real-terminal coverage is `cargo test -p otto-app --test tui_pty` and `cargo test -p otto-app --test tui_attach_pty`, or `make test-tui` for both.

When changing CLI or terminal frontend behavior, update this guide and any affected canonical docs, schemas, tests, or command descriptions in the same PR. Keep binary-facing behavior and feature defaults aligned with the manifest and tests.
