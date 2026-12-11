//! The `otto` binary: flag parsing, process lifecycle, and the composition of
//! the frontends over [`otto_runtime::runtime`], [`otto_http_server`] and [`otto_acp`].
//!
//! The composition root lives here rather than in `main.rs` so the whole
//! startup path is reachable from integration tests without spawning a process.
//! The terminal frontend (`terminal::tui`, `terminal::cli::repl`,
//! `terminal::cli::login`) lives in this crate under [`terminal`].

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
pub mod terminal;
pub mod terminate;
pub mod trust;
pub mod workflow;
pub mod workspace_command;
