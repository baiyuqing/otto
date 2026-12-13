//! The workspace file tools: `read`, `write` and `edit`.
//!
//! Every tool resolves paths through [`otto_workspace::confined::Workspace`],
//! which rejects escapes from the selected workspace after canonical-path and
//! symlink validation. The edit tool serializes writes to one path itself.

pub mod edit;
pub mod read;
pub mod write;
