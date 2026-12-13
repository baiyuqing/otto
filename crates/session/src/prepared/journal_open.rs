//! Descriptor-relative journal opening and file-type checks for prepared sessions.

use std::fs::Metadata;
use std::path::Path;

use otto_core::session::PiError;
use otto_fs::files::{FileDriver, JournalFile, JournalOpen};

pub(super) fn open_listed_prepared_session_file(
    driver: &dyn FileDriver,
    root: &str,
    workspace: &str,
    basename: &str,
) -> Result<(Box<dyn JournalFile>, Metadata), PiError> {
    let root_dir = driver.open_root(Path::new(root)).map_err(|error| {
        map_path_open_error(
            error,
            "open session root",
            "session root is a symlink",
            "session root is not a directory",
        )
    })?;
    let key =
        otto_workspace::identity::session_key(workspace).map_err(crate::fsops::workspace_error)?;
    let workspace_dir = root_dir.open_directory(&key).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            PiError::invalid("listed session directory no longer exists")
        } else {
            map_path_open_error(
                error,
                "open listed session directory",
                "session directory is a symlink",
                "session directory is not a directory",
            )
        }
    })?;
    let (workspace_dir, basename) = if let Some(basename) = basename.strip_prefix("archive/") {
        let archive = workspace_dir.open_directory("archive").map_err(|error| {
            map_path_open_error(
                error,
                "open listed archive directory",
                "archive directory is a symlink",
                "archive path is not a directory",
            )
        })?;
        (archive, basename)
    } else {
        (workspace_dir, basename)
    };
    let file = workspace_dir
        .open_journal(basename, JournalOpen::ReadWrite)
        .map_err(|error| {
            map_path_open_error(
                error,
                "open listed session file",
                "listed session file is a symlink",
                "listed session file is not a regular file",
            )
        })?;
    let metadata = file
        .metadata()
        .map_err(|error| PiError::other(format!("stat listed session file: {error}")))?;
    if !metadata.is_file() {
        return Err(PiError::invalid(
            "listed session file is not a regular file",
        ));
    }
    Ok((file, metadata))
}

pub(super) fn open_prepared_session_file_no_follow(
    driver: &dyn FileDriver,
    path: &Path,
) -> Result<(Box<dyn JournalFile>, Metadata), PiError> {
    let parent = path
        .parent()
        .ok_or_else(|| PiError::invalid("session file has no parent"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| PiError::invalid("session file name is not a valid component"))?;
    let root = driver.open_root(parent).map_err(|error| {
        map_path_open_error(
            error,
            "open session directory",
            "session directory is a symlink",
            "session directory is not a directory",
        )
    })?;
    let file = root
        .open_journal(name, JournalOpen::ReadWrite)
        .map_err(|error| {
            map_path_open_error(
                error,
                "open session file",
                "session file is a symlink",
                "session file is not a regular file",
            )
        })?;
    let metadata = file
        .metadata()
        .map_err(|error| PiError::other(format!("stat session file: {error}")))?;
    if !metadata.is_file() {
        return Err(PiError::invalid("session file is not a regular file"));
    }
    Ok((file, metadata))
}

fn map_path_open_error(
    error: std::io::Error,
    operation: &str,
    symlink: &str,
    non_regular: &str,
) -> PiError {
    match error.raw_os_error() {
        Some(libc::ELOOP) => PiError::invalid(symlink),
        Some(libc::EISDIR) | Some(libc::ENOTDIR) => PiError::invalid(non_regular),
        _ if error.kind() == std::io::ErrorKind::InvalidInput => PiError::invalid(non_regular),
        _ => PiError::other(format!("{operation}: {error}")),
    }
}
