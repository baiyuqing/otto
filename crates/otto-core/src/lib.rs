//! Provider-neutral core of Otto.
//!
//! This crate uses no filesystem, network, process, or wall-clock API: callers
//! inject the clock and the identifier generator. `tests/io_boundary.rs` is
//! the architecture guard for that rule.

pub mod agent;
pub mod agent_error;
pub mod approval;
pub mod budget;
pub mod claude;
pub mod config;
#[cfg(feature = "conformance")]
pub mod conformance;
pub mod diagnostics;
pub mod goal;
pub mod inbox;
pub mod mailbox;
pub mod memory;
pub mod model;
pub mod openaicompat;
pub mod openairesponses;
pub mod operation;
pub mod progress;
pub mod provider;
#[cfg(test)]
mod provider_dialect_tests;
pub mod redactor;
pub mod safetext;
pub mod session;
pub mod tool;
pub mod wire;
