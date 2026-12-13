//! Workspace path normalization and the workspace identity lock, reporting
//! failures as [`PiError`].

use otto_core::session::PiError;
use otto_platform::fsops::{self, Dir, clean_go_path};
use std::fs::File;
use std::io;
use std::path::Path;

/// Takes the exclusive lock on `dir`, the directory of a workspace identity.
pub fn lock_directory(dir: &Dir) -> Result<File, PiError> {
    fsops::posix::lock_directory(dir)
        .map_err(|_| PiError::other("workspace identity is busy or unavailable"))
}

/// The absolute, symlink-resolved form of a workspace path. A path that does
/// not exist yet is only made absolute and lexically cleaned.
pub fn canonical_workspace(path: &Path) -> Result<String, PiError> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| PiError::other(format!("resolve workspace path: {error}")))?
            .join(path)
    };
    match absolute.canonicalize() {
        Ok(canonical) => Ok(canonical.to_string_lossy().into_owned()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(clean_go_path(&absolute.to_string_lossy()))
        }
        Err(error) => Err(PiError::other(format!(
            "resolve workspace symlinks: {error}"
        ))),
    }
}
