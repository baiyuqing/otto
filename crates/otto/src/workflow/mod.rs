//! Durable, workspace-scoped multi-agent workflows.
pub mod approval;
pub mod contracts;
pub mod error;
pub mod observer;
pub(crate) mod provenance;
pub mod repository;
pub mod service;
pub(crate) mod settlement;
pub mod sqlite;
pub(crate) use sqlite::observer as observer_projection;
pub(crate) use sqlite::observer_step as observer_step_projection;
pub(crate) use sqlite::observer_transcript as observer_transcript_projection;
pub(crate) mod tool;
pub use crate::workflow::sqlite::SqliteWorkflowStore as Store;
pub use contracts::*;
pub use error::Error;
pub use repository::WorkflowStore;
pub use service::{Catalog, Controller, Executor};

#[cfg(test)]
pub(crate) mod conversation_tests;
#[cfg(test)]
mod settlement_tests;
