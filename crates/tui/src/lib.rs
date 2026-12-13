//! The terminal user interface of an Otto session: the full-screen TUI (`tui`)
//! and the line REPL, login and slash-command code it uses (`cli`). It builds
//! on `otto_assembly` and `otto_controller` for the runtime and on `otto_http_client` for the
//! `--attach` mode.

pub mod cli;
pub mod osc7501;
pub mod osc7577;
pub mod program_resume;
pub mod tui;
