//! The `otto` binary: flag parsing, process lifecycle, and the composition of
//! the frontends over [`otto_assembly`] and [`otto_controller`], [`otto_http_server`] and [`otto_acp`].
//!
//! The composition root lives here rather than in `main.rs` so the whole
//! startup path is reachable from integration tests without spawning a process.
//! The terminal frontend (`otto_tui::tui`, `otto_tui::cli::repl`,
//! `otto_tui::cli::login`) lives in the `otto-tui` crate.

pub mod acp;
pub mod config_command;
pub mod flags;
pub mod mcp;
pub mod panic_cleanup;
pub mod plugin;
pub mod resume_token;
pub mod run;
pub mod sandbox_setup;
pub mod serve;
mod session_retention;
pub mod setup;
pub mod storage;
pub mod terminate;
pub mod trust;
pub mod workflow_command;
pub mod workspace_command;
