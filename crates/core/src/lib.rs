//! Provider-neutral core of Otto.
//!
//! This crate uses no filesystem, network, process, or wall-clock API: callers
//! inject the clock and the identifier generator. `tests/io_boundary.rs` is
//! the architecture guard for that rule.

pub mod agent_error;
pub mod approval;
pub mod budget;
#[cfg(feature = "conformance")]
pub mod conformance;
pub mod diagnostics;
pub mod duration_text;
pub mod goal;
pub mod inbox;
pub mod mailbox;
pub mod memory;
pub mod model;
pub mod model_limits;
pub mod operation;
pub mod progress;
pub mod provider;
pub mod redactor;
pub mod safetext;
pub mod session;
pub mod tool;
