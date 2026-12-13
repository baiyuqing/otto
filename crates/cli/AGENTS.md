# The otto-cli crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the command-line frontend and composition root. The `otto` binary (`[[bin]]
  name = "otto"`, `src/main.rs`) and the composition root `otto_cli::run` in
  `src/run.rs`. It owns command parsing, flags, subcommands (`serve`, `acp`,
  `config`, `setup`, `plugin`, `storage`, ...), process
  lifecycle and the terminal frontend in `src/terminal/`: `terminal::tui` is
  the full-screen TUI, local and `--attach`, and `terminal::cli` holds
  `login`, `repl` and `repl_commands` (the line REPL, the slash commands and
  the login flows), which `tui` also uses. Entry points:
  `terminal::tui::run_with_observer_bindings`, `terminal::tui::attach`,
  `terminal::cli::repl`, `terminal::cli::login`.
- Dependencies are one-way: this crate is last. It imports `otto-core`,
  `otto-transcript`, `otto-agent`, `otto-config`, `otto-events`, `otto-transcript-view`, `otto-application`, `otto-http-client`, `otto-http-server` and `otto-acp`. No other crate imports it.
- Domain behavior belongs in `otto-application` (`app` is the shared lifecycle),
  HTTP in `otto-http-server` and `otto-http-client`, ACP in `otto-acp`. A
  command module, TUI presenter or REPL command calls them and does not
  reimplement them. Keep the dependency directions inside `terminal::tui`
  that `tests/tui_boundary.rs` checks (interaction kernel, feature
  presenters, rendering).
- Unit tests sit beside the modules (`cargo test -p otto-cli --lib`).
  Integration tests are in `tests/`: the binary, ACP, serve, signal, PTY,
  version and plugin CLI tests, plus `binary_harness/`. Run one with
  `cargo test -p otto-cli --test <name>`. The terminal PTY tests are
  `tui_pty` and `tui_attach_pty` (`make test-tui` runs both) and the TUI
  dependency boundary is `tui_boundary`.
- `tests/version.rs` checks the shared version in `Cargo.lock` for `otto-application`,
  `otto-core`, `otto-agent`, `otto-config`, `otto-events`, `otto-transcript-view`, `otto-http-client`, `otto-http-server`, `otto-acp` and `otto-cli`.
- Scaffolding comes from `otto_application::fixtures` through the `test-support`
  dev-dependency. A test-only item in `otto-application` that this crate needs is public
  and gated `#[cfg(any(test, feature = "test-support"))]`.
- Build with `cargo build -p otto-cli` or `cargo build`.
- Under `src/terminal/`, code files stay at 800 lines and 200 characters per
  line, and a new module is not named `utils`, `helpers`, `common`, `misc`,
  `types` or `config`.
