//! The identity of a workspace directory and its file-access boundary.
//!
//! - [`confined`]: the [`confined::Workspace`] that file tools may not leave.
//! - [`git_read_only`]: the write refusal for `.git` metadata and the identity
//!   marker.
//! - [`identity`]: the persistent ownership marker `.otto/workspace.json`.
//! - [`admission`]: which requested directories a multi-workspace host admits.
//! - [`path`]: workspace path normalization and the identity lock.
//!
//! [`workspace_key`] returns the stable session directory key of a workspace.

pub mod admission;
pub mod confined;
mod error;
pub mod git_read_only;
pub mod identity;
pub mod path;

pub use error::Error;

use std::path::Path;

/// The marker's stable session key, or the legacy digest when no marker exists.
pub fn workspace_key(workspace: &Path) -> Result<String, Error> {
    let canonical = path::canonical_workspace(workspace)?;
    identity::session_key(&canonical)
}

#[cfg(test)]
mod lib_tests;
