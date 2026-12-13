# The otto-cli crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the command-line frontend and composition root. The `otto` binary (`[[bin]]
  name = "otto"`, `src/main.rs`) and the composition root `otto_cli::run` in
  `src/run.rs`. It owns command parsing, flags, subcommands (`serve`, `acp`,
  `config`, `setup`, `plugin`, `storage`, ...) and process lifecycle. The
  terminal user interface (the full-screen TUI and the line REPL) is in
  [`otto-tui`](../tui/AGENTS.md). This crate calls
  `otto_tui::tui::run_with_observer_bindings`, `otto_tui::tui::attach`,
  `otto_tui::cli::repl` and `otto_tui::cli::login`.
- Dependencies are one-way: this crate is last. It imports `otto-core`,
  `otto-transcript`, `otto-config`, `otto-assembly`, `otto-controller`, `otto-tui`, `otto-http-server` and `otto-acp`. No other crate imports it.
- Domain behavior belongs in `otto-assembly` (agent construction) and `otto-controller` (the shared session lifecycle),
  HTTP in `otto-http-server` and `otto-http-client`, ACP in `otto-acp`, the
  terminal interface in `otto-tui`. A command module calls them and does not
  reimplement them.
- Unit tests sit beside the modules (`cargo test -p otto-cli --lib`).
  Integration tests are in `tests/`: the binary, ACP, serve, signal, PTY,
  version and plugin CLI tests, plus `binary_harness/`. Run one with
  `cargo test -p otto-cli --test <name>`. The terminal PTY tests are
  `tui_pty` and `tui_attach_pty` (`make test-tui` runs both). They drive the
  `otto` binary, so they stay here, while the TUI dependency boundary
  (`tui_boundary`) is in `otto-tui`.
- `tests/version.rs` checks the shared version in `Cargo.lock` for `otto-assembly`,
  `otto-controller`, `otto-core`, `otto-agent`, `otto-config`, `otto-events`, `otto-transcript-view`, `otto-http-client`, `otto-http-server`, `otto-acp`, `otto-tui` and `otto-cli`.
- Scaffolding comes from `otto_assembly::fixtures` through the `test-support`
  dev-dependency. A test-only item in `otto-assembly` that this crate needs is public
  and gated `#[cfg(any(test, feature = "test-support"))]`.
- Build with `cargo build -p otto-cli` or `cargo build`.
