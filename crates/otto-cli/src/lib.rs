//! The `otto` binary: flag parsing, process lifecycle, and the composition of
//! the frontends over [`otto::runtime`], [`otto_server`] and [`otto_acp`].
//!
//! The composition root lives here rather than in `main.rs` so the whole
//! startup path is reachable from integration tests without spawning a process.
//! The terminal frontend (`otto_terminal::tui`, `otto_terminal::cli::repl`, `otto_terminal::cli::login`)
//! still lives in the `otto` crate.

pub mod acp;
pub mod config_command;
pub mod flags;
pub mod mcp;
pub mod memory_command;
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
pub mod workflow;
pub mod workspace_command;
