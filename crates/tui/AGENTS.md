# The otto-tui crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the terminal user interface for an Otto session. `tui` is the
  full-screen TUI, local and `--attach`. `cli` holds `login`, `repl` and
  `repl_commands` (the line REPL, the slash commands and the login flows),
  which `tui` also uses. `osc7501`, `osc7577` and `program_resume` encode and
  use the program status and program resume terminal reports. Entry points:
  `tui::run_with_observer_bindings`, `tui::attach::run_with_observer_bindings`,
  `cli::repl::Repl`, `cli::login`.
- Dependencies are one-way: this crate sits below `otto-cli`. It imports
  `otto-assembly`, `otto-controller`, `otto-http-client`, `otto-core`, `otto-transcript`,
  `otto-agent`, `otto-events`, `otto-transcript-view` and the other crates
  listed in `Cargo.toml`. It never imports `otto-cli`. Only `otto-cli` imports it.
- Domain behavior belongs in `otto-assembly` (agent construction) and
  `otto-controller` (the shared session lifecycle), and HTTP in `otto-http-client`. A TUI presenter or REPL command
  calls them and does not reimplement them. Keep the dependency directions
  inside `tui` that `tests/tui_boundary.rs` checks (interaction kernel,
  feature presenters, rendering). `tui` may import `cli`, and `cli` never
  imports `tui`.
- Unit tests sit beside the modules (`cargo test -p otto-tui --lib`). The
  PTY tests that drive the `otto` binary (`tui_pty`, `tui_attach_pty`,
  `tui_observer_pty`, `tui_queued_input_pty`, `tui_markdown_pty`, `tui_tool_rows`,
  `program_resume_pty`) stay in `crates/cli/tests/`; `make test-tui` runs the
  first two.
- Scaffolding comes from `otto_assembly::fixtures` and `otto_controller::fixtures` through the `test-support`
  dev-dependency.
- Code files stay at 800 lines and 200 characters per line, and a new module
  is not named `utils`, `helpers`, `common`, `misc`, `types` or `config`.
- Build with `cargo build -p otto-tui`. Release version numbers follow
  `tests/version.rs` in `otto-cli`.
